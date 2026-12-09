#[cfg(test)]
use super::projection::record_v3_observability_event;
use super::projection::{
    merge_v3_obs_request_meta, resolve_v3_obs_raw_artifact_ref, v3_runtime_usage_is_zero_issue,
};
use super::types::*;
use std::collections::{BTreeMap, VecDeque};
use std::path::PathBuf;
use std::sync::{mpsc, Arc, RwLock};
use std::time::{SystemTime, UNIX_EPOCH};

const V3_WEBUI_RECENT_REQUEST_CAPACITY: usize = 10_000;
const V3_WEBUI_PERSISTENCE_QUEUE_CAPACITY: usize = 1_024;
const V3_WEBUI_PERSISTENCE_GAP_CAPACITY: usize = 256;
pub(crate) const V3_WEBUI_HISTORY_MAX_BYTES: u64 = 64 * 1024 * 1024;

/// in-process cache used to merge lifecycle fields and enforce terminal
/// immutability; every accepted event is also appended to the JSONL store.
#[derive(Debug, Clone)]
pub(crate) struct V3WebuiObservability {
    pub(crate) inner: Arc<std::sync::Mutex<V3WebuiObservabilityInner>>,
    #[cfg_attr(test, allow(dead_code))] // Production exposes this path to console readers.
    pub(crate) persistence_path: Option<Arc<std::path::PathBuf>>,
    pub(crate) persistence_writer: Option<V3WebuiObservabilityPersistenceWriter>,
    pub(crate) alarm: Arc<RwLock<Option<String>>>,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct V3WebuiObservabilityInner {
    pub(crate) requests: BTreeMap<String, V3ObsRequestRow>,
}

#[derive(Debug)]
pub(crate) enum V3WebuiObservabilityPersistenceCommand {
    Append {
        row: V3ObsRequestRow,
        attempt_ordinal: Option<u64>,
    },
    Flush(mpsc::Sender<Result<(), String>>),
    Shutdown(mpsc::Sender<Result<(), String>>),
}

#[derive(Debug, Clone)]
pub(crate) struct V3WebuiObservabilityQueueGap {
    pub(crate) listener_id: u16,
    pub(crate) request_key: String,
    pub(crate) started_epoch_ms: u64,
}

#[derive(Debug, Default)]
pub(crate) struct V3WebuiObservabilityPersistenceGaps {
    pub(crate) pending: VecDeque<V3WebuiObservabilityQueueGap>,
    pub(crate) dropped_listeners: std::collections::BTreeSet<u16>,
}

impl V3WebuiObservabilityPersistenceGaps {
    pub(crate) fn push(&mut self, gap: V3WebuiObservabilityQueueGap) {
        if self.pending.len() >= V3_WEBUI_PERSISTENCE_GAP_CAPACITY {
            self.dropped_listeners.insert(gap.listener_id);
            return;
        }
        self.pending.push_back(gap);
    }
}

#[derive(Debug, Clone)]
pub(crate) struct V3WebuiObservabilityGapQueue {
    pub(crate) pending: Arc<std::sync::Mutex<V3WebuiObservabilityPersistenceGaps>>,
}

impl V3WebuiObservabilityGapQueue {
    pub(crate) fn new() -> Self {
        Self {
            pending: Arc::new(std::sync::Mutex::new(
                V3WebuiObservabilityPersistenceGaps::default(),
            )),
        }
    }

    pub(crate) fn push(&self, gap: V3WebuiObservabilityQueueGap, alarm: &RwLock<Option<String>>) {
        match self.pending.lock() {
            Ok(mut pending) => pending.push(gap),
            Err(error) => set_v3_webui_observability_alarm(
                alarm,
                format!("observability persistence gap state poisoned: {error}"),
            ),
        }
    }

    pub(crate) fn front(&self) -> Result<Option<V3WebuiObservabilityQueueGap>, String> {
        self.pending
            .lock()
            .map(|pending| pending.pending.front().cloned())
            .map_err(|error| format!("observability persistence gap state poisoned: {error}"))
    }

    pub(crate) fn pop_front(&self) -> Result<(), String> {
        self.pending
            .lock()
            .map(|mut pending| {
                pending.pending.pop_front();
            })
            .map_err(|error| format!("observability persistence gap state poisoned: {error}"))
    }

    pub(crate) fn first_dropped_listener(&self) -> Result<Option<u16>, String> {
        self.pending
            .lock()
            .map(|pending| pending.dropped_listeners.first().copied())
            .map_err(|error| format!("observability persistence gap state poisoned: {error}"))
    }

    pub(crate) fn clear_dropped_listener(&self, listener_id: u16) -> Result<(), String> {
        self.pending
            .lock()
            .map(|mut pending| {
                pending.dropped_listeners.remove(&listener_id);
            })
            .map_err(|error| format!("observability persistence gap state poisoned: {error}"))
    }
}

#[derive(Debug, Clone)]
pub(crate) struct V3WebuiObservabilityPersistenceWriter {
    pub(crate) gaps: V3WebuiObservabilityGapQueue,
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
        let gaps = V3WebuiObservabilityGapQueue::new();
        let pending_write_error = Arc::new(std::sync::Mutex::new(None));
        let writer_alarm = Arc::clone(&alarm);
        let writer_gaps = gaps.clone();
        let writer_pending_error = Arc::clone(&pending_write_error);
        #[cfg(test)]
        let fact_limits = take_v3_webui_test_fact_limits().unwrap_or_default();
        #[cfg(not(test))]
        let fact_limits =
            routecodex_v3_debug::observability_store::V3ProviderUsagePersistenceLimits::default();
        let spawned = Self::spawn_writer(
            path,
            receiver,
            writer_gaps,
            writer_alarm,
            writer_pending_error,
            history_max_bytes,
            fact_limits,
        );
        Self::after_spawn(
            gaps,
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
        gaps: V3WebuiObservabilityGapQueue,
        writer_alarm: Arc<RwLock<Option<String>>>,
        pending_write_error: Arc<std::sync::Mutex<Option<String>>>,
        history_max_bytes: u64,
        fact_limits: routecodex_v3_debug::observability_store::V3ProviderUsagePersistenceLimits,
    ) -> std::io::Result<std::thread::JoinHandle<()>> {
        #[cfg(test)]
        {
            if take_v3_webui_force_writer_spawn_failure() {
                return Err(std::io::Error::other(
                    "injected observability persistence writer start failure",
                ));
            }
        }
        let spawned = std::thread::Builder::new()
            .name("v3-webui-observability-writer".to_string())
            .spawn(move || {
                let store =
                    match routecodex_v3_debug::V3ProviderUsagePersistenceStore::open_with_limits(
                        &path,
                        fact_limits,
                    ) {
                        Ok(store) => store,
                        Err(error) => {
                            set_v3_webui_observability_alarm(
                                &writer_alarm,
                                format!(
                                "observability persistence write failed: store open failed: {error}"
                            ),
                            );
                            return;
                        }
                    };
                run_v3_webui_observability_persistence_writer(
                    store,
                    receiver,
                    gaps,
                    writer_alarm,
                    pending_write_error,
                    history_max_bytes,
                );
            });
        spawned
    }

    pub(crate) fn after_spawn(
        gaps: V3WebuiObservabilityGapQueue,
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
            gaps,
            alarm,
            pending_write_error,
            history_max_bytes,
            lifecycle,
        }
    }

    pub(crate) fn enqueue(&self, row: V3ObsRequestRow, attempt_ordinal: Option<u64>) {
        let listener_id = row.scope.port;
        let request_key = row.request_key.clone();
        let started_epoch_ms = row.started_epoch_ms;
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
            let error = sender
                .try_send(V3WebuiObservabilityPersistenceCommand::Append {
                    row,
                    attempt_ordinal,
                })
                .err();
            if error.is_some() {
                // Seal admission and rejected-work coverage under the same lock.
                self.gaps.push(
                    V3WebuiObservabilityQueueGap {
                        listener_id,
                        request_key,
                        started_epoch_ms,
                    },
                    &self.alarm,
                );
            }
            error
        };
        if let Some(error) = error {
            set_v3_webui_observability_alarm(
                &self.alarm,
                format!("observability persistence queue rejected row: {error}"),
            );
        }
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn flush(&self) -> Result<(), String> {
        let (receipt_sender, receipt_receiver) = mpsc::channel();
        let sender = self
            .lifecycle
            .state
            .lock()
            .map_err(|error| format!("observability persistence lifecycle poisoned: {error}"))?
            .sender
            .as_ref()
            .cloned()
            .ok_or_else(|| "observability persistence writer is closed".to_string())?;
        sender
            .send(V3WebuiObservabilityPersistenceCommand::Flush(
                receipt_sender,
            ))
            .map_err(|error| format!("observability persistence writer unavailable: {error}"))?;
        receipt_receiver
            .recv()
            .map_err(|error| format!("observability persistence flush receipt missing: {error}"))?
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

    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn close(&self) -> Result<(), String> {
        let (sender, thread) = {
            let mut state = self.lifecycle.state.lock().map_err(|error| {
                format!("observability persistence lifecycle poisoned: {error}")
            })?;
            if let Some(result) = state.close_result.clone() {
                return result;
            }
            let sender = state
                .sender
                .take()
                .ok_or_else(|| "observability persistence writer was not started".to_string())?;
            let thread = state.thread.take();
            (sender, thread)
        };
        let result = self.finish_close(sender, thread);
        self.set_close_result(result.clone())?;
        result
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
    mut store: routecodex_v3_debug::V3ProviderUsagePersistenceStore,
    receiver: mpsc::Receiver<V3WebuiObservabilityPersistenceCommand>,
    gaps: V3WebuiObservabilityGapQueue,
    writer_alarm: Arc<RwLock<Option<String>>>,
    pending_write_error: Arc<std::sync::Mutex<Option<String>>>,
    history_max_bytes: u64,
) {
    if let Err(error) = store.backfill_detail() {
        set_v3_webui_observability_alarm(
            &writer_alarm,
            format!("provider usage backfill failed: {error}"),
        );
    }
    while let Ok(command) = receiver.recv() {
        match command {
            V3WebuiObservabilityPersistenceCommand::Append {
                row,
                attempt_ordinal,
            } => {
                let result = V3WebuiObservability::persist_usage_then_detail(
                    &mut store,
                    &row,
                    attempt_ordinal,
                    history_max_bytes,
                );
                if let Err(error) = result {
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
                    .map(|mut pending| pending.take());
                let gap_result = persist_queue_gaps(&mut store, &gaps);
                let result = match (gap_result, pending_result) {
                    (Err(gap_error), Err(pending_error)) => {
                        Err(format!("{pending_error}; {gap_error}"))
                    }
                    (Err(error), _) | (Ok(()), Err(error)) => Err(error),
                    (Ok(()), Ok(Some(error))) => Err(error),
                    (Ok(()), Ok(None)) => Ok(()),
                };
                if let Err(ref error) = result {
                    set_v3_webui_observability_alarm(&writer_alarm, error.clone());
                }
                let _ = receipt.send(result);
            }
            V3WebuiObservabilityPersistenceCommand::Shutdown(receipt) => {
                let pending_result = pending_write_error
                    .lock()
                    .map_err(|error| {
                        format!("observability persistence write error state poisoned: {error}")
                    })
                    .map(|mut pending| pending.take());
                let gap_result = persist_queue_gaps(&mut store, &gaps);
                let close_result = store
                    .close_generation()
                    .map_err(|error| format!("observability persistence close failed: {error}"));
                let pending_error = pending_result.unwrap_or_else(Some);
                let errors: Vec<_> = [pending_error, gap_result.err(), close_result.err()]
                    .into_iter()
                    .flatten()
                    .collect();
                let result = if errors.is_empty() {
                    Ok(())
                } else {
                    Err(errors.join("; "))
                };
                if let Err(ref error) = result {
                    set_v3_webui_observability_alarm(&writer_alarm, error.clone());
                }
                let _ = receipt.send(result);
                break;
            }
        }
    }
}

fn persist_queue_gaps(
    store: &mut routecodex_v3_debug::V3ProviderUsagePersistenceStore,
    gaps: &V3WebuiObservabilityGapQueue,
) -> Result<(), String> {
    while let Some(gap) = gaps.front()? {
        store
            .persist_queue_gap(
                gap.listener_id,
                &gap.request_key,
                gap.started_epoch_ms,
                "persistence_queue_rejected",
            )
            .map_err(|error| format!("observability persistence queue gap failed: {error}"))?;
        gaps.pop_front()?;
    }
    while let Some(listener_id) = gaps.first_dropped_listener()? {
        store
            .mark_coverage_gap_only(listener_id, "persistence_gap_queue_overflow")
            .map_err(|error| format!("observability persistence gap overflow failed: {error}"))?;
        gaps.clear_dropped_listener(listener_id)?;
    }
    store
        .flush()
        .map_err(|error| format!("observability persistence queue gap failed: {error}"))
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
pub(crate) fn set_v3_webui_force_writer_spawn_failure() {
    V3_WEBUI_FORCE_WRITER_SPAWN_FAILURE.with(|flag| flag.set(true));
}

#[cfg(test)]
pub(crate) fn take_v3_webui_force_writer_spawn_failure() -> bool {
    V3_WEBUI_FORCE_WRITER_SPAWN_FAILURE.with(|flag| flag.replace(false))
}

#[cfg(test)]
thread_local! {
    pub(crate) static V3_WEBUI_TEST_HISTORY_MAX_BYTES: std::cell::Cell<Option<u64>> =
        const { std::cell::Cell::new(None) };
    pub(crate) static V3_WEBUI_TEST_FACT_LIMITS: std::cell::Cell<
        Option<routecodex_v3_debug::observability_store::V3ProviderUsagePersistenceLimits>,
    > = const { std::cell::Cell::new(None) };
}

#[cfg(test)]
pub(crate) fn take_v3_webui_test_history_max_bytes() -> Option<u64> {
    V3_WEBUI_TEST_HISTORY_MAX_BYTES.with(|limit| limit.take())
}

#[cfg(test)]
pub(crate) fn set_v3_webui_test_fact_limits(
    limits: routecodex_v3_debug::observability_store::V3ProviderUsagePersistenceLimits,
) {
    V3_WEBUI_TEST_FACT_LIMITS.with(|cell| cell.set(Some(limits)));
}

#[cfg(test)]
pub(crate) fn take_v3_webui_test_fact_limits(
) -> Option<routecodex_v3_debug::observability_store::V3ProviderUsagePersistenceLimits> {
    V3_WEBUI_TEST_FACT_LIMITS.with(|cell| cell.take())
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
            persistence_path: path.map(Arc::new),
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

    #[allow(dead_code)] // Available to console readers; unit consumers use explicit paths.
    pub(crate) fn persistence_path(&self) -> Option<PathBuf> {
        self.persistence_path.as_deref().cloned()
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn flush_persistence(&self) -> Result<(), String> {
        match self.persistence_writer.as_ref() {
            Some(writer) => writer.flush(),
            None => Ok(()),
        }
    }

    pub(crate) async fn flush_persistence_for_exec(&self) -> Result<(), String> {
        match self.persistence_writer.as_ref() {
            Some(writer) => writer.flush_for_exec().await,
            None => Ok(()),
        }
    }

    #[allow(dead_code)] // Synchronous lifecycle helper for consumers outside async shutdown.
    pub(crate) fn close_persistence(&self) -> Result<(), String> {
        match self.persistence_writer.as_ref() {
            Some(writer) => writer.close(),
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
    pub(crate) fn alarm(&self) -> Option<String> {
        self.alarm
            .read()
            .map(|alarm| alarm.clone())
            .unwrap_or_else(|error| Some(format!("observability alarm lock poisoned: {error}")))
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

    /// Record a lifecycle event, upserting the mutable row for requestKey.
    /// Returns Ok(sequence) on success; Err(e) is explicit and never becomes success.
    #[cfg(test)]
    #[allow(dead_code)] // Test convenience API; current tests use observed records directly.
    pub(crate) fn record(
        &self,
        event_type: V3ObsEventType,
        request_key: &str,
        scope: V3ObsScope,
        meta: V3ObsRequestMeta,
    ) -> Result<u64, String> {
        record_v3_observability_event(
            self,
            event_type,
            request_key,
            scope,
            meta,
            &crate::V3RuntimeObservability::default(),
        )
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
        let mut persistence_attempt_ordinal = None;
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
                V3ObsEventType::ProviderAttemptStarted => row.attempts += 1,
                V3ObsEventType::ProviderAttemptFailed => {
                    row.failed_attempts += 1;
                    let attempt_index = row.attempts.max(1);
                    if let Some(truth) = row.meta.observed_error.as_mut() {
                        truth.attempt_index = Some(attempt_index);
                    }
                    persistence_attempt_ordinal = Some(attempt_index);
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
            writer.enqueue(row, persistence_attempt_ordinal);
        }
        Ok(1)
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn append_persisted_row(
        path: &std::path::Path,
        row: &V3ObsRequestRow,
    ) -> Result<(), String> {
        Self::append_persisted_row_with_limit(path, row, V3_WEBUI_HISTORY_MAX_BYTES)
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

    pub(crate) fn persist_usage_then_detail(
        store: &mut routecodex_v3_debug::V3ProviderUsagePersistenceStore,
        row: &V3ObsRequestRow,
        attempt_ordinal: Option<u64>,
        max_history_bytes: u64,
    ) -> Result<(), String> {
        let path = store.observability_path().to_path_buf();
        let value = serde_json::to_value(row)
            .map_err(|error| format!("encode observability record failed: {error}"))?;
        let fact_result =
            store.persist_row_before_detail(&value, attempt_ordinal, attempt_ordinal.is_some());
        if let Err(fact_error) = fact_result {
            let detail_result =
                routecodex_v3_debug::v3_webui_observability_append_row_without_retention_hard_cap(
                    &path,
                    &value,
                    max_history_bytes,
                );
            let (failure_result, detail_overflowed) = match detail_result {
                Ok(()) => (
                    Err(format!(
                        "persist provider usage fact failed: {fact_error}; detail appended within hard limit without retention"
                    )),
                    false,
                ),
                Err(detail_error) => {
                    (
                        Err(format!(
                            "persist provider usage fact failed: {fact_error}; detail dropped at hard limit: {detail_error}; fact_write_failed_detail_overflow"
                        )),
                        true,
                    )
                }
            };
            let _ = store.mark_fact_write_failure(
                row.scope.port,
                row.started_epoch_ms,
                detail_overflowed,
            );
            return failure_result;
        }
        Self::append_persisted_row_with_limit(&path, row, max_history_bytes).map_err(
            |detail_error| {
                if let Err(gap_error) = store.mark_gap(
                    row.scope.port,
                    &row.request_key,
                    attempt_ordinal,
                    "detail_append_failed",
                ) {
                    return format!(
                        "write observability store failed: {detail_error}; mark detail gap failed: {gap_error}"
                    );
                }
                format!("write observability store failed: {detail_error}")
            },
        )?;
        store
            .mark_detail_started(row.scope.port, row.started_epoch_ms)
            .map_err(|error| format!("mark provider usage detail coverage failed: {error}"))
    }
}
