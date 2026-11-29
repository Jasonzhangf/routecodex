mod persistence;
mod projection;
mod types;

pub(crate) use persistence::V3WebuiObservability;
pub(crate) use projection::{
    build_v3_obs_request_key, record_v3_observability_event, record_v3_webui_error_projection,
    v3_obs_error_projection_for_direct_frame, v3_obs_lane_holds_typed_error06,
    V3_OBS_SOURCE_ERROR01_CLIENT_DISCONNECT,
};
pub(crate) use types::{
    V3ObsErrorProjection, V3ObsErrorTruth, V3ObsEventType, V3ObsRequestMeta, V3ObsScope,
};

#[cfg(test)]
pub(crate) use persistence::*;
#[cfg(test)]
pub(crate) use projection::*;
#[cfg(test)]
pub(crate) use types::*;

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::collections::{BTreeMap, VecDeque};
    use std::sync::{mpsc, Arc, RwLock};
    use std::time::{Duration, SystemTime, UNIX_EPOCH};
    use serde_json::Value;
    include!("../webui_observability_tests.rs");

    use routecodex_v3_debug::observability_store::{
        v3_provider_usage_read_generation, v3_webui_observability_read_provider_usage,
        v3_webui_observability_read_provider_usage_with_limits, V3ProviderUsageFact,
        V3ProviderUsageFactResult,
    };
    #[cfg(unix)]
    use std::os::unix::fs::MetadataExt;
    use std::path::PathBuf;

    fn observed_usage(input: u64, output: u64) -> crate::V3RuntimeObservability {
        crate::V3RuntimeObservability {
            usage: Some(crate::V3RuntimeUsageSummary {
                input_tokens: Some(input),
                output_tokens: Some(output),
                total_tokens: Some(input.saturating_add(output)),
                cached_tokens: None,
                cache_read_input_tokens: None,
                cache_creation_input_tokens: None,
            }),
            ..Default::default()
        }
    }

    fn provider_meta(req: &str, provider: &str) -> V3ObsRequestMeta {
        V3ObsRequestMeta {
            request_id: req.to_string(),
            endpoint: "/v1/responses".to_string(),
            provider_id: Some(provider.to_string()),
            provider: Some(provider.to_string()),
            entry_protocol: Some("responses".to_string()),
            ..Default::default()
        }
    }

    fn isolated_store(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "v3-provider-usage-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("system time")
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).expect("isolated store directory");
        dir
    }

    fn recount_terminal(
        observability: &V3WebuiObservability,
        key: &str,
        port: u16,
        req: &str,
        provider: &str,
        observed: &crate::V3RuntimeObservability,
    ) {
        record_observed(
            observability,
            V3ObsEventType::Completed,
            key,
            scope(port),
            provider_meta(req, provider),
            observed,
        )
        .expect("terminal replay");
        observability
            .flush_persistence()
            .expect("terminal persistence flush");
    }

    #[test]
    fn provider_usage_backfill_reads_historical_attempts_without_overwriting_facts() {
        let dir = isolated_store("raw-backfill");
        let records = dir.join("records.jsonl");
        std::fs::create_dir_all(&dir).unwrap();
        let key = build_v3_obs_request_key(4444, "r-historical");
        let rows = [
            serde_json::json!({
                "request_key": key,
                "event_type": "request.started",
                "started_epoch_ms": 10,
                "updated_epoch_ms": 10,
                "scope": { "port": 4444 },
                "meta": { "request_id": "r-historical" }
            }),
            serde_json::json!({
                "request_key": key,
                "event_type": "request.provider_attempt_failed",
                "started_epoch_ms": 10,
                "updated_epoch_ms": 20,
                "scope": { "port": 4444 },
                "meta": {
                    "request_id": "r-historical",
                    "provider_id": "p-old",
                    "observed_error": { "attempt_index": 1 }
                }
            }),
            serde_json::json!({
                "request_key": key,
                "event_type": "request.completed",
                "started_epoch_ms": 10,
                "updated_epoch_ms": 30,
                "finished_epoch_ms": 30,
                "scope": { "port": 4444 },
                "meta": { "request_id": "r-historical", "provider_id": "p-new" },
                "result": "success",
                "usage": { "input_tokens": 40, "output_tokens": 5, "total_tokens": 45 }
            }),
        ];
        for row in &rows {
            routecodex_v3_debug::v3_webui_observability_append_row(&records, row).unwrap();
        }

        routecodex_v3_debug::v3_provider_usage_backfill_detail(&records).unwrap();
        let read = v3_webui_observability_read_provider_usage(&records).unwrap();
        assert!(read.facts.iter().any(|fact| {
            fact.request_key == key
                && fact.attempt_ordinal == Some(1)
                && fact.provider_id.as_deref() == Some("p-old")
                && fact.result == V3ProviderUsageFactResult::FailedAttempt
        }));
        let terminal = read
            .facts
            .iter()
            .find(|fact| fact.request_key == key && fact.attempt_ordinal.is_none())
            .expect("terminal historical fact");
        assert_eq!(terminal.provider_id.as_deref(), Some("p-new"));

        routecodex_v3_debug::v3_provider_usage_backfill_detail(&records).unwrap();
        let replay = v3_webui_observability_read_provider_usage(&records).unwrap();
        assert_eq!(replay.facts.len(), read.facts.len());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn provider_usage_survives_backfill_detail_rotation_restart_and_corrected_attribution() {
        V3_WEBUI_TEST_HISTORY_MAX_BYTES.with(|limit| limit.set(Some(2000)));
        let dir = isolated_store("lifecycle");
        let records = dir.join("records.jsonl");
        let hash = build_v3_obs_request_key(4444, "r-hash");
        let backfill = build_v3_obs_request_key(4444, "r-backfill");
        let retry = build_v3_obs_request_key(7777, "r-retry");

        let first = V3WebuiObservability::with_persistence_path(Some(records.clone()));
        record_observed(
            &first,
            V3ObsEventType::Completed,
            &hash,
            scope(4444),
            provider_meta("r-hash", "p1"),
            &observed_usage(100, 20),
        )
        .unwrap();
        first.flush_persistence().unwrap();
        let before_backfill = std::fs::File::open(&records).unwrap();
        record_observed(
            &first,
            V3ObsEventType::Completed,
            &backfill,
            scope(4444),
            provider_meta("r-backfill", "p-backfill"),
            &observed_usage(7, 3),
        )
        .unwrap();
        first.flush_persistence().unwrap();
        assert_ne!(
            std::fs::metadata(&records).unwrap().ino(),
            before_backfill.metadata().unwrap().ino(),
            "backfill must exercise a detail compaction round"
        );
        drop(before_backfill);
        let before_first_attempt = std::fs::File::open(&records).unwrap();
        record(
            &first,
            V3ObsEventType::ProviderAttemptStarted,
            &retry,
            scope(7777),
            provider_meta("r-retry", "p-a"),
        )
        .unwrap();
        record(
            &first,
            V3ObsEventType::ProviderAttemptFailed,
            &retry,
            scope(7777),
            provider_meta("r-retry", "p-a"),
        )
        .unwrap();
        first.flush_persistence().unwrap();
        assert_ne!(
            std::fs::metadata(&records).unwrap().ino(),
            before_first_attempt.metadata().unwrap().ino(),
            "attempt detail must exercise the second compaction round"
        );
        drop(before_first_attempt);
        assert!(
            std::fs::metadata(&records).unwrap().len() <= 2_000,
            "each compaction round must enforce the configured retention threshold"
        );
        record(
            &first,
            V3ObsEventType::ProviderAttemptStarted,
            &retry,
            scope(7777),
            provider_meta("r-retry", "p-b"),
        )
        .unwrap();
        record(
            &first,
            V3ObsEventType::ProviderAttemptFailed,
            &retry,
            scope(7777),
            provider_meta("r-retry", "p-b"),
        )
        .unwrap();
        record_observed(
            &first,
            V3ObsEventType::Completed,
            &retry,
            scope(7777),
            provider_meta("r-retry", "p-b"),
            &observed_usage(50, 10),
        )
        .unwrap();
        first.flush_persistence().unwrap();
        recount_terminal(
            &first,
            &hash,
            4444,
            "r-hash",
            "p1",
            &observed_usage(100, 20),
        );
        recount_terminal(
            &first,
            &retry,
            7777,
            "r-retry",
            "p-b",
            &observed_usage(50, 10),
        );

        let stale_detail = V3ObsRequestRow {
            request_key: retry.clone(),
            event_type: V3ObsEventType::Completed.as_str().to_string(),
            started_epoch_ms: 1,
            updated_epoch_ms: 2,
            finished_epoch_ms: Some(2),
            meta: provider_meta("r-retry", "p-a"),
            scope: scope(7777),
            result: Some("success".to_string()),
            usage: Some(V3ObsUsageSummary {
                input_tokens: Some(999),
                output_tokens: Some(999),
                total_tokens: Some(1998),
                ..Default::default()
            }),
            ..Default::default()
        };
        drop(first);
        let second = V3WebuiObservability::load_persisted(&records);
        V3WebuiObservability::append_persisted_row(&records, &stale_detail).unwrap();
        second.flush_persistence().unwrap();

        let read = v3_webui_observability_read_provider_usage(&records).unwrap();
        assert_eq!(
            read.facts.len(),
            5,
            "three terminal requests and two stable ordinal attempts remain five facts"
        );
        let retry_facts = read
            .facts
            .iter()
            .filter(|fact| fact.listener_id == 7777 && fact.request_key == retry)
            .collect::<Vec<_>>();
        assert_eq!(retry_facts.len(), 3);
        assert!(retry_facts.iter().any(|fact| {
            fact.attempt_ordinal == Some(1)
                && fact.provider_id.as_deref() == Some("p-a")
                && fact.result == V3ProviderUsageFactResult::FailedAttempt
        }));
        assert!(retry_facts.iter().any(|fact| {
            fact.attempt_ordinal == Some(2)
                && fact.provider_id.as_deref() == Some("p-b")
                && fact.result == V3ProviderUsageFactResult::FailedAttempt
        }));
        let corrected = retry_facts
            .iter()
            .find(|fact| fact.attempt_ordinal.is_none())
            .expect("terminal fact");
        assert_eq!(corrected.provider_id.as_deref(), Some("p-b"));
        assert_eq!(
            corrected
                .usage
                .as_ref()
                .and_then(|usage| usage.get("input_tokens"))
                .and_then(serde_json::Value::as_u64),
            Some(50)
        );
        let coverage = read
            .coverage_for(4444)
            .expect("listener statistics coverage");
        assert!(coverage.statistics_started_epoch_ms.is_some());
        assert!(coverage.detail_started_epoch_ms.is_some());
        assert!(coverage.detail_incomplete);
        assert!(coverage.gaps.iter().any(|gap| gap == "detail_unavailable"));
        assert!(read.coverage_for(7777).is_some());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn provider_usage_restart_after_fact_success_and_detail_failure_keeps_corrected_attribution() {
        let dir = isolated_store("detail-failure");
        let records = dir.join("records.jsonl");
        let key = build_v3_obs_request_key(4444, "r-detail-failure");
        let first = V3WebuiObservability::with_persistence_path(Some(records.clone()));
        record_observed(
            &first,
            V3ObsEventType::Completed,
            &key,
            scope(4444),
            provider_meta("r-detail-failure", "p-new"),
            &observed_usage(11, 4),
        )
        .unwrap();
        first.flush_persistence().unwrap();

        std::fs::remove_file(&records).unwrap();
        std::fs::create_dir(&records).unwrap();
        record_observed(
            &first,
            V3ObsEventType::Completed,
            &key,
            scope(4444),
            provider_meta("r-detail-failure", "p-new"),
            &observed_usage(11, 4),
        )
        .unwrap();
        assert!(first
            .flush_persistence()
            .unwrap_err()
            .contains("write observability store failed"));
        drop(first);

        std::fs::remove_dir(&records).unwrap();
        let legacy = V3ObsRequestRow {
            request_key: key.clone(),
            event_type: V3ObsEventType::Completed.as_str().to_string(),
            started_epoch_ms: 10,
            updated_epoch_ms: 20,
            finished_epoch_ms: Some(20),
            meta: provider_meta("r-detail-failure", "p-old"),
            scope: scope(4444),
            result: Some("success".to_string()),
            usage: Some(V3ObsUsageSummary {
                input_tokens: Some(1),
                output_tokens: Some(1),
                total_tokens: Some(2),
                ..Default::default()
            }),
            ..Default::default()
        };
        V3WebuiObservability::append_persisted_row(&records, &legacy).unwrap();
        let restarted = V3WebuiObservability::load_persisted(&records);

        let read = v3_webui_observability_read_provider_usage(&records).unwrap();
        let terminal = read
            .facts
            .iter()
            .find(|fact| {
                fact.listener_id == 4444
                    && fact.request_key == key
                    && fact.attempt_ordinal.is_none()
            })
            .expect("terminal fact");
        assert_eq!(terminal.provider_id.as_deref(), Some("p-new"));
        assert_eq!(
            terminal
                .usage
                .as_ref()
                .and_then(|usage| usage.get("input_tokens"))
                .and_then(serde_json::Value::as_u64),
            Some(11)
        );
        assert!(terminal
            .gaps
            .iter()
            .any(|gap| gap == "detail_append_failed"));
        assert!(read
            .coverage_for(4444)
            .expect("coverage")
            .gaps
            .iter()
            .any(|gap| gap == "detail_append_failed"));

        let later = build_v3_obs_request_key(4444, "r-later");
        record_observed(
            &restarted,
            V3ObsEventType::Completed,
            &later,
            scope(4444),
            provider_meta("r-later", "p-new"),
            &observed_usage(5, 2),
        )
        .unwrap();
        restarted.flush_persistence().unwrap();
        let after_success = v3_webui_observability_read_provider_usage(&records).unwrap();
        assert!(after_success
            .coverage_for(4444)
            .expect("coverage after success")
            .gaps
            .iter()
            .any(|gap| gap == "detail_append_failed"));
        assert!(after_success
            .facts
            .iter()
            .find(|fact| fact.listener_id == 4444 && fact.request_key == key)
            .expect("terminal after later success")
            .gaps
            .iter()
            .any(|gap| gap == "detail_append_failed"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn provider_usage_marks_incomplete_detail_without_claiming_unfinished_request_usage() {
        let dir = isolated_store("incomplete");
        let records = dir.join("records.jsonl");
        std::fs::create_dir_all(records.parent().unwrap()).unwrap();
        let complete = serde_json::json!({
            "schema_version": 1,
            "row": {
                "request_key": "4444:r-complete",
                "event_type": "request.completed",
                "started_epoch_ms": 10,
                "updated_epoch_ms": 20,
                "finished_epoch_ms": 20,
                "scope": { "port": 4444 },
                "meta": { "request_id": "r-complete", "provider_id": "p1" },
                "result": "success",
                "usage": { "input_tokens": 10, "output_tokens": 0, "total_tokens": 10 }
            }
        });
        let active = serde_json::json!({
            "schema_version": 1,
            "row": {
                "request_key": "4444:r-active",
                "event_type": "request.started",
                "started_epoch_ms": 30,
                "updated_epoch_ms": 30,
                "scope": { "port": 4444 },
                "meta": { "request_id": "r-active" }
            }
        });
        let fragment = "{\"schema_version\":1,\"row\":{\"request_key\":\"4444:r-half\"";
        std::fs::write(&records, format!("{complete}\n{active}\n{fragment}")).unwrap();
        let observability = V3WebuiObservability::load_persisted(&records);
        observability.flush_persistence().unwrap();
        let read = v3_webui_observability_read_provider_usage(&records).unwrap();
        assert!(read.facts.iter().any(|fact| {
            fact.request_key == "4444:r-active"
                && fact.result == V3ProviderUsageFactResult::Active
                && fact.usage.is_none()
        }));
        let coverage = read.coverage_for(4444).expect("coverage");
        assert!(coverage.detail_incomplete);
        assert!(coverage
            .gaps
            .iter()
            .any(|gap| gap == "incomplete_detail_tail"));
        assert!(coverage.detail_started_epoch_ms.unwrap_or(u64::MAX) <= 10);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn issue_f8c64a9_exec_flush_remains_cancellable_when_writer_is_slow() {
        let (sender, receiver) = mpsc::sync_channel(1);
        let writer = V3WebuiObservabilityPersistenceWriter {
            gaps: V3WebuiObservabilityGapQueue::new(),
            alarm: Arc::new(RwLock::new(None)),
            pending_write_error: Arc::new(std::sync::Mutex::new(None)),
            history_max_bytes: V3_WEBUI_HISTORY_MAX_BYTES,
            lifecycle: Arc::new(V3WebuiObservabilityPersistenceWriterLifecycle::new(
                sender, false,
            )),
        };
        let result = tokio::time::timeout(
            std::time::Duration::from_millis(30),
            writer.flush_for_exec(),
        )
        .await;
        assert!(
            result.is_err(),
            "an unanswered writer must yield to the timeout"
        );
        assert!(matches!(
            receiver.try_recv(),
            Ok(V3WebuiObservabilityPersistenceCommand::Flush(_))
        ));
        drop(receiver);
        drop(writer);
    }

    #[tokio::test]
    async fn issue_f8c64a9_close_yields_and_retains_terminal_ownership() {
        let (sender, receiver) = mpsc::sync_channel(1);
        let (queued_tx, queued_rx) = mpsc::channel();
        sender
            .try_send(V3WebuiObservabilityPersistenceCommand::Flush(queued_tx))
            .unwrap();
        let writer = V3WebuiObservabilityPersistenceWriter {
            gaps: V3WebuiObservabilityGapQueue::new(),
            alarm: Arc::new(RwLock::new(None)),
            pending_write_error: Arc::new(std::sync::Mutex::new(None)),
            history_max_bytes: V3_WEBUI_HISTORY_MAX_BYTES,
            lifecycle: Arc::new(V3WebuiObservabilityPersistenceWriterLifecycle::new(
                sender, true,
            )),
        };
        let (release_tx, release_rx) = mpsc::channel();
        writer.lifecycle.attach_thread(std::thread::spawn(move || {
            release_rx.recv().unwrap();
            if let V3WebuiObservabilityPersistenceCommand::Flush(receipt) = receiver.recv().unwrap()
            {
                receipt.send(Ok(())).unwrap();
            } else {
                panic!("accepted queued work was lost");
            }
            if let V3WebuiObservabilityPersistenceCommand::Shutdown(receipt) =
                receiver.recv().unwrap()
            {
                receipt.send(Ok(())).unwrap();
                std::thread::sleep(std::time::Duration::from_millis(30));
            } else {
                panic!("expected terminal command");
            }
        }));
        // Release even on a blocking baseline or failed assertion.
        let releaser = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(150));
            release_tx.send(()).unwrap();
        });
        let pending =
            tokio::time::timeout(std::time::Duration::from_millis(30), writer.close_async()).await;
        let was_pending = pending.is_err();
        if was_pending {
            assert!(writer
                .lifecycle
                .state
                .lock()
                .unwrap()
                .close_result
                .is_none());
            assert!(writer.lifecycle.state.lock().unwrap().sender.is_none());
            writer.close_async().await.unwrap();
        }
        releaser.join().unwrap();
        assert_eq!(queued_rx.recv().unwrap(), Ok(()));
        assert!(
            was_pending,
            "close blocked the runtime instead of yielding to the deadline"
        );
        assert_eq!(
            writer.lifecycle.state.lock().unwrap().close_result,
            Some(Ok(()))
        );
    }

    #[test]
    fn issue_f8c64a9_drop_does_not_wait_for_slow_writer() {
        let (sender, receiver) = mpsc::sync_channel(1);
        let lifecycle = V3WebuiObservabilityPersistenceWriterLifecycle::new(sender, true);
        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let (finished_tx, finished_rx) = mpsc::channel();
        lifecycle.attach_thread(std::thread::spawn(move || {
            if let Ok(V3WebuiObservabilityPersistenceCommand::Shutdown(receipt)) = receiver.recv() {
                entered_tx.send(()).unwrap();
                release_rx.recv().unwrap();
                let _ = receipt.send(Ok(()));
                finished_tx.send(()).unwrap();
            }
        }));
        let (dropped_tx, dropped_rx) = mpsc::channel();
        let dropper = std::thread::spawn(move || {
            drop(lifecycle);
            dropped_tx.send(()).unwrap();
        });
        entered_rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .unwrap();
        let returned_while_writer_held = dropped_rx
            .recv_timeout(std::time::Duration::from_millis(100))
            .is_ok();
        release_tx.send(()).unwrap();
        dropper.join().unwrap();
        finished_rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .unwrap();
        assert!(
            returned_while_writer_held,
            "dropping the lifecycle blocked on the writer"
        );
    }

    #[test]
    fn provider_usage_queue_rejection_is_a_visible_gap() {
        let (sender, receiver) = mpsc::sync_channel(1);
        let alarm = Arc::new(RwLock::new(None));
        let gaps = V3WebuiObservabilityGapQueue::new();
        let pending_write_error = Arc::new(std::sync::Mutex::new(None));
        let writer = V3WebuiObservabilityPersistenceWriter {
            gaps: gaps.clone(),
            alarm: Arc::clone(&alarm),
            pending_write_error: Arc::clone(&pending_write_error),
            history_max_bytes: V3_WEBUI_HISTORY_MAX_BYTES,
            lifecycle: Arc::new(V3WebuiObservabilityPersistenceWriterLifecycle::new(
                sender.clone(),
                true,
            )),
        };
        let key = build_v3_obs_request_key(4444, "r-queue");
        sender
            .send(V3WebuiObservabilityPersistenceCommand::Append {
                row: V3ObsRequestRow {
                    request_key: build_v3_obs_request_key(4444, "r-queue-fill"),
                    scope: scope(4444),
                    ..Default::default()
                },
                attempt_ordinal: None,
            })
            .unwrap();
        writer.enqueue(
            V3ObsRequestRow {
                request_key: key.clone(),
                event_type: V3ObsEventType::Completed.as_str().to_string(),
                started_epoch_ms: 100,
                scope: scope(4444),
                result: Some("success".to_string()),
                ..Default::default()
            },
            None,
        );
        assert!(alarm
            .read()
            .unwrap()
            .as_deref()
            .is_some_and(|message| message.contains("queue rejected")));
        let dir = isolated_store("queue-rejection");
        let records = dir.join("records.jsonl");
        let spawned = V3WebuiObservabilityPersistenceWriter::spawn_writer(
            records.clone(),
            receiver,
            gaps.clone(),
            Arc::clone(&alarm),
            Arc::clone(&pending_write_error),
            V3_WEBUI_HISTORY_MAX_BYTES,
            routecodex_v3_debug::observability_store::V3ProviderUsagePersistenceLimits::default(),
        )
        .expect("real persistence writer");
        let completed = V3ObsRequestRow {
            request_key: build_v3_obs_request_key(4444, "r-queue-later"),
            event_type: V3ObsEventType::Completed.as_str().to_string(),
            started_epoch_ms: 200,
            updated_epoch_ms: 200,
            finished_epoch_ms: Some(200),
            scope: scope(4444),
            result: Some("success".to_string()),
            ..Default::default()
        };
        writer.flush().expect("drain queue gap through real writer");
        writer.enqueue(completed.clone(), None);
        writer.flush().expect("later successful persistence");
        drop(writer);
        spawned.join().expect("real persistence writer completion");
        let read = v3_webui_observability_read_provider_usage(&records).unwrap();
        assert!(read
            .coverage_for(4444)
            .unwrap()
            .gaps
            .iter()
            .any(|gap| gap == "persistence_queue_rejected"));
        assert!(read.facts.iter().any(|fact| {
            fact.request_key == completed.request_key
                && fact.result == V3ProviderUsageFactResult::Success
        }));
        assert!(read
            .facts
            .iter()
            .any(|fact| fact.request_key == "4444:r-queue-fill"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    pub(crate) fn terminal_close_returns_pending_write_failure_after_joining_the_writer() {
        let limits = routecodex_v3_debug::observability_store::V3ProviderUsagePersistenceLimits {
            latest_encoded_fact_bytes: 8_192,
            max_facts: 1,
            physical_fact_log_bytes: 8_192,
            complete_fact_bytes: 8_192,
            companion_state_bytes: 64 * 1024,
        };
        let (writer, dir, records) =
            terminal_close_test_writer("terminal-close-write-failure", limits);
        writer.enqueue(terminal_close_test_row(4444, "terminal-first", 10), None);
        writer.flush().expect("first accepted fact");
        writer.enqueue(terminal_close_test_row(4444, "terminal-capacity", 20), None);
        let error = writer
            .close()
            .expect_err("terminal close must retain an accepted capacity failure");
        assert!(
            error.contains("capacity"),
            "unexpected close error: {error}"
        );
        assert!(
            !v3_provider_usage_read_generation(&records).unwrap().open,
            "failed terminal close must still close generation before returning"
        );
        assert!(writer.close().is_err(), "terminal close must remain sticky");
        drop(writer);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    pub(crate) fn terminal_close_waits_for_queued_work_before_closing_generation() {
        let (writer, dir, records) = terminal_close_test_writer(
            "terminal-close-accepted-work",
            routecodex_v3_debug::observability_store::V3ProviderUsagePersistenceLimits::default(),
        );
        writer.enqueue(terminal_close_test_row(4444, "queued-terminal", 10), None);
        writer.close().expect("terminal close");
        let read = v3_webui_observability_read_provider_usage(&records).unwrap();
        assert_eq!(
            read.facts.len(),
            1,
            "accepted work must be processed before close"
        );
        assert!(!v3_provider_usage_read_generation(&records).unwrap().open);
        drop(writer);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn issue_f8c64a9_async_close_preserves_real_records_and_write_error() {
        let limits = routecodex_v3_debug::observability_store::V3ProviderUsagePersistenceLimits {
            latest_encoded_fact_bytes: 8_192,
            max_facts: 1,
            physical_fact_log_bytes: 8_192,
            complete_fact_bytes: 8_192,
            companion_state_bytes: 64 * 1024,
        };
        let (writer, dir, records) =
            terminal_close_test_writer("async-close-write-failure", limits);
        writer.enqueue(terminal_close_test_row(4444, "async-first", 10), None);
        let flushing = writer.clone();
        tokio::task::spawn_blocking(move || flushing.flush())
            .await
            .unwrap()
            .unwrap();
        writer.enqueue(terminal_close_test_row(4444, "async-capacity", 20), None);
        let error = writer.close_async().await.unwrap_err();
        assert!(error.contains("capacity"), "{error}");
        assert_eq!(
            v3_webui_observability_read_provider_usage(&records)
                .unwrap()
                .facts
                .len(),
            1
        );
        assert!(!v3_provider_usage_read_generation(&records).unwrap().open);
        assert_eq!(writer.close_async().await.unwrap_err(), error);
        drop(writer);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn issue_f8c64a9_drop_reaper_preserves_accepted_records() {
        let (writer, dir, records) = terminal_close_test_writer(
            "drop-accepted-work",
            routecodex_v3_debug::observability_store::V3ProviderUsagePersistenceLimits::default(),
        );
        writer.enqueue(terminal_close_test_row(4444, "drop-terminal", 10), None);
        drop(writer);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        loop {
            if v3_provider_usage_read_generation(&records)
                .map(|generation| !generation.open && generation.last_normal_end_epoch_ms.is_some())
                .unwrap_or(false)
            {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "reaper did not close generation"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(
            v3_webui_observability_read_provider_usage(&records)
                .unwrap()
                .facts
                .len(),
            1
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn provider_usage_queue_gap_write_failure_is_retried_before_later_success() {
        let (sender, receiver) = mpsc::sync_channel(1);
        let alarm = Arc::new(RwLock::new(None));
        let gaps = V3WebuiObservabilityGapQueue::new();
        let pending_write_error = Arc::new(std::sync::Mutex::new(None));
        let writer = V3WebuiObservabilityPersistenceWriter {
            gaps: gaps.clone(),
            alarm: Arc::clone(&alarm),
            pending_write_error: Arc::clone(&pending_write_error),
            history_max_bytes: V3_WEBUI_HISTORY_MAX_BYTES,
            lifecycle: Arc::new(V3WebuiObservabilityPersistenceWriterLifecycle::new(
                sender.clone(),
                true,
            )),
        };
        sender
            .send(V3WebuiObservabilityPersistenceCommand::Append {
                row: V3ObsRequestRow {
                    request_key: build_v3_obs_request_key(4444, "r-gap-fill"),
                    scope: scope(4444),
                    ..Default::default()
                },
                attempt_ordinal: None,
            })
            .unwrap();
        let first = build_v3_obs_request_key(4444, "r-gap-first");
        let second = build_v3_obs_request_key(4444, "r-gap-second");
        for (request_key, started_epoch_ms) in [(&first, 100), (&second, 200)] {
            writer.enqueue(
                V3ObsRequestRow {
                    request_key: request_key.clone(),
                    event_type: V3ObsEventType::Completed.as_str().to_string(),
                    started_epoch_ms,
                    scope: scope(4444),
                    result: Some("success".to_string()),
                    ..Default::default()
                },
                None,
            );
        }
        let dir = isolated_store("queue-gap-retry");
        let records = dir.join("records.jsonl");
        routecodex_v3_debug::v3_provider_usage_append_fact(
            &records,
            V3ProviderUsageFact {
                listener_id: 4444,
                request_key: build_v3_obs_request_key(4444, "r-existing"),
                attempt_ordinal: None,
                request_started_epoch_ms: 1,
                result: V3ProviderUsageFactResult::Success,
                provider_id: Some("p-existing".to_string()),
                usage: Some(serde_json::json!({"input_tokens": 1})),
                gaps: Vec::new(),
            },
        )
        .expect("seed readable facts file");
        let coverage_path =
            routecodex_v3_debug::observability_store::v3_provider_usage_coverage_path(&records);
        std::fs::write(&coverage_path, b"[]").expect("seed readable coverage file");
        let store = routecodex_v3_debug::V3ProviderUsagePersistenceStore::open(&records)
            .expect("open real persistence store");
        std::fs::remove_file(&coverage_path).expect("remove coverage file");
        std::fs::create_dir(&coverage_path).expect("make coverage write fail");
        let spawned = std::thread::Builder::new()
            .name("v3-webui-observability-retry-test".to_string())
            .spawn({
                let gaps = gaps.clone();
                let alarm = Arc::clone(&alarm);
                let pending_write_error = Arc::clone(&pending_write_error);
                move || {
                    run_v3_webui_observability_persistence_writer(
                        store,
                        receiver,
                        gaps,
                        alarm,
                        pending_write_error,
                        V3_WEBUI_HISTORY_MAX_BYTES,
                    )
                }
            })
            .expect("real persistence writer loop");
        writer
            .flush()
            .expect_err("coverage failure must retain retryable queue gaps");
        std::fs::remove_dir(&coverage_path).expect("restore coverage path");
        let _ = writer.flush();
        writer.flush().expect("retry retained queue gaps");

        let completed = V3ObsRequestRow {
            request_key: build_v3_obs_request_key(4444, "r-gap-later-success"),
            event_type: V3ObsEventType::Completed.as_str().to_string(),
            started_epoch_ms: 300,
            updated_epoch_ms: 300,
            finished_epoch_ms: Some(300),
            scope: scope(4444),
            result: Some("success".to_string()),
            ..Default::default()
        };
        writer.enqueue(completed.clone(), None);
        writer.flush().expect("later successful persistence");
        drop(writer);
        spawned.join().expect("real persistence writer completion");

        let read = v3_webui_observability_read_provider_usage(&records).unwrap();
        assert!(read
            .coverage_for(4444)
            .expect("coverage")
            .gaps
            .iter()
            .any(|gap| gap == "persistence_queue_rejected"));
        assert!(read.facts.iter().any(|fact| {
            fact.request_key == completed.request_key
                && fact.result == V3ProviderUsageFactResult::Success
        }));
        for request_key in [first, second] {
            let fact = read
                .facts
                .iter()
                .find(|fact| fact.request_key == request_key)
                .expect("retried queue gap fact");
            assert!(fact
                .gaps
                .iter()
                .any(|gap| gap == "persistence_queue_rejected"));
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn provider_usage_queue_rejection_survives_normal_shutdown_without_flush() {
        let (sender, receiver) = mpsc::sync_channel(1);
        let alarm = Arc::new(RwLock::new(None));
        let gaps = V3WebuiObservabilityGapQueue::new();
        let pending_write_error = Arc::new(std::sync::Mutex::new(None));
        let writer = V3WebuiObservabilityPersistenceWriter {
            gaps: gaps.clone(),
            alarm: Arc::clone(&alarm),
            pending_write_error: Arc::clone(&pending_write_error),
            history_max_bytes: V3_WEBUI_HISTORY_MAX_BYTES,
            lifecycle: Arc::new(V3WebuiObservabilityPersistenceWriterLifecycle::new(
                sender.clone(),
                true,
            )),
        };
        sender
            .send(V3WebuiObservabilityPersistenceCommand::Append {
                row: V3ObsRequestRow {
                    request_key: build_v3_obs_request_key(4444, "r-shutdown-fill"),
                    scope: scope(4444),
                    ..Default::default()
                },
                attempt_ordinal: None,
            })
            .unwrap();
        writer.enqueue(
            V3ObsRequestRow {
                request_key: build_v3_obs_request_key(4444, "r-shutdown-gap"),
                event_type: V3ObsEventType::Completed.as_str().to_string(),
                started_epoch_ms: 100,
                scope: scope(4444),
                result: Some("success".to_string()),
                ..Default::default()
            },
            None,
        );
        let dir = isolated_store("shutdown-gap");
        let records = dir.join("records.jsonl");
        let spawned = V3WebuiObservabilityPersistenceWriter::spawn_writer(
            records.clone(),
            receiver,
            gaps,
            Arc::clone(&alarm),
            pending_write_error,
            V3_WEBUI_HISTORY_MAX_BYTES,
            routecodex_v3_debug::observability_store::V3ProviderUsagePersistenceLimits::default(),
        )
        .expect("real persistence writer");

        writer.lifecycle.attach_thread(spawned);
        writer.close().expect("normal writer shutdown");

        let read = v3_webui_observability_read_provider_usage(&records).unwrap();
        assert!(read
            .coverage_for(4444)
            .expect("coverage")
            .gaps
            .iter()
            .any(|gap| gap == "persistence_queue_rejected"));
        assert!(!v3_provider_usage_read_generation(&records).unwrap().open);
        drop(writer);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn provider_usage_fact_failure_appends_detail_only_within_hard_limit() {
        let dir = isolated_store("fact-failure");
        let records = dir.join("records.jsonl");
        std::fs::create_dir_all(&dir).unwrap();
        let mut store =
            routecodex_v3_debug::V3ProviderUsagePersistenceStore::open(&records).unwrap();
        std::fs::create_dir(routecodex_v3_debug::v3_provider_usage_facts_path(&records)).unwrap();
        let row = V3ObsRequestRow {
            request_key: build_v3_obs_request_key(4444, "r-fact-failure"),
            event_type: V3ObsEventType::Completed.as_str().to_string(),
            started_epoch_ms: 10,
            updated_epoch_ms: 20,
            finished_epoch_ms: Some(20),
            scope: scope(4444),
            result: Some("success".to_string()),
            usage: Some(V3ObsUsageSummary {
                input_tokens: Some(9),
                output_tokens: Some(1),
                total_tokens: Some(10),
                ..Default::default()
            }),
            ..Default::default()
        };
        V3WebuiObservability::append_persisted_row(&records, &row).unwrap();
        let within_limit =
            V3WebuiObservability::persist_usage_then_detail(&mut store, &row, None, 100_000)
                .unwrap_err();
        assert!(within_limit.contains("detail appended within hard limit without retention"));
        let rows = routecodex_v3_debug::v3_webui_observability_read_raw_rows(&records).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(
            rows.last()
                .and_then(|row| row.get("request_key"))
                .and_then(serde_json::Value::as_str),
            Some(row.request_key.as_str())
        );
        let inode_before = std::fs::metadata(&records).unwrap().ino();
        let error =
            V3WebuiObservability::persist_usage_then_detail(&mut store, &row, None, 1).unwrap_err();
        assert!(error.contains("detail dropped at hard limit"));
        assert_eq!(std::fs::metadata(&records).unwrap().ino(), inode_before);
        let rows = routecodex_v3_debug::v3_webui_observability_read_raw_rows(&records).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(
            rows.last()
                .and_then(|row| row.get("request_key"))
                .and_then(serde_json::Value::as_str),
            Some(row.request_key.as_str())
        );
        std::fs::remove_dir(routecodex_v3_debug::v3_provider_usage_facts_path(&records)).unwrap();
        let read = v3_webui_observability_read_provider_usage(&records).unwrap();
        assert!(read
            .coverage_for(4444)
            .expect("coverage")
            .gaps
            .iter()
            .any(|gap| gap == "provider_usage_fact_write_failed"));
        assert!(read
            .coverage_for(4444)
            .expect("coverage")
            .gaps
            .iter()
            .any(|gap| gap == "provider_usage_fact_write_failed_detail_overflow"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn provider_usage_detail_started_is_only_recorded_after_detail_append() {
        let dir = isolated_store("detail-start");
        let records = dir.join("records.jsonl");
        std::fs::create_dir_all(&dir).unwrap();
        let mut store =
            routecodex_v3_debug::V3ProviderUsagePersistenceStore::open(&records).unwrap();
        std::fs::create_dir(&records).unwrap();
        let row = V3ObsRequestRow {
            request_key: build_v3_obs_request_key(4444, "r-detail-start"),
            event_type: V3ObsEventType::Completed.as_str().to_string(),
            started_epoch_ms: 50,
            updated_epoch_ms: 60,
            finished_epoch_ms: Some(60),
            scope: scope(4444),
            result: Some("success".to_string()),
            ..Default::default()
        };
        assert!(
            V3WebuiObservability::persist_usage_then_detail(&mut store, &row, None, 100_000,)
                .unwrap_err()
                .contains("write observability store failed")
        );
        std::fs::remove_dir(&records).unwrap();
        let read = v3_webui_observability_read_provider_usage(&records).unwrap();
        let coverage = read.coverage_for(4444).expect("statistics coverage");
        assert_eq!(coverage.statistics_started_epoch_ms, Some(50));
        assert_eq!(coverage.detail_started_epoch_ms, None);
        assert!(coverage
            .gaps
            .iter()
            .any(|gap| gap == "detail_append_failed"));
        drop(store);
        let mut store =
            routecodex_v3_debug::V3ProviderUsagePersistenceStore::open(&records).unwrap();
        V3WebuiObservability::persist_usage_then_detail(&mut store, &row, None, 100_000).unwrap();
        let read = v3_webui_observability_read_provider_usage(&records).unwrap();
        assert_eq!(
            read.coverage_for(4444)
                .expect("detail coverage")
                .detail_started_epoch_ms,
            Some(50)
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn provider_usage_capacity_rejection_survives_real_writer_success_and_shutdown() {
        let (sender, receiver) = mpsc::sync_channel(1);
        let alarm = Arc::new(RwLock::new(None));
        let gaps = V3WebuiObservabilityGapQueue::new();
        let pending_write_error = Arc::new(std::sync::Mutex::new(None));
        let writer = V3WebuiObservabilityPersistenceWriter {
            gaps: gaps.clone(),
            alarm: Arc::clone(&alarm),
            pending_write_error: Arc::clone(&pending_write_error),
            history_max_bytes: 100_000,
            lifecycle: Arc::new(V3WebuiObservabilityPersistenceWriterLifecycle::new(
                sender.clone(),
                true,
            )),
        };
        let dir = isolated_store("capacity-real-writer");
        let records = dir.join("records.jsonl");
        let limits = routecodex_v3_debug::observability_store::V3ProviderUsagePersistenceLimits {
            latest_encoded_fact_bytes: 8_192,
            max_facts: 1,
            physical_fact_log_bytes: 8_192,
            complete_fact_bytes: 8_192,
            companion_state_bytes: 64 * 1024,
        };
        let spawned = V3WebuiObservabilityPersistenceWriter::spawn_writer(
            records.clone(),
            receiver,
            gaps,
            Arc::clone(&alarm),
            Arc::clone(&pending_write_error),
            100_000,
            limits,
        )
        .expect("real persistence writer");

        let first_key = build_v3_obs_request_key(4444, "r-capacity-first");
        let second_key = build_v3_obs_request_key(4444, "r-capacity-second");
        let first = V3ObsRequestRow {
            request_key: first_key.clone(),
            event_type: V3ObsEventType::Completed.as_str().to_string(),
            started_epoch_ms: 10,
            updated_epoch_ms: 10,
            finished_epoch_ms: Some(10),
            scope: scope(4444),
            result: Some("success".to_string()),
            meta: provider_meta("r-capacity-first", "p1"),
            usage: Some(V3ObsUsageSummary {
                input_tokens: Some(1),
                output_tokens: Some(1),
                total_tokens: Some(2),
                ..Default::default()
            }),
            ..Default::default()
        };
        sender
            .send(V3WebuiObservabilityPersistenceCommand::Append {
                row: first,
                attempt_ordinal: None,
            })
            .unwrap();
        let flush_receipt = mpsc::channel();
        sender
            .send(V3WebuiObservabilityPersistenceCommand::Flush(
                flush_receipt.0,
            ))
            .unwrap();
        let _ = flush_receipt.1.recv();

        let rejected = V3ObsRequestRow {
            request_key: second_key,
            event_type: V3ObsEventType::Completed.as_str().to_string(),
            started_epoch_ms: 20,
            updated_epoch_ms: 20,
            finished_epoch_ms: Some(20),
            scope: scope(4444),
            result: Some("success".to_string()),
            meta: provider_meta("r-capacity-second", "p2"),
            usage: Some(V3ObsUsageSummary {
                input_tokens: Some(2),
                output_tokens: Some(2),
                total_tokens: Some(4),
                ..Default::default()
            }),
            ..Default::default()
        };
        writer.enqueue(rejected, None);
        let rejection_receipt = mpsc::channel();
        sender
            .send(V3WebuiObservabilityPersistenceCommand::Flush(
                rejection_receipt.0,
            ))
            .unwrap();
        let rejection_error = rejection_receipt
            .1
            .recv()
            .expect("capacity rejection receipt")
            .expect_err("capacity rejection must stay explicit");
        assert!(rejection_error.contains("capacity"));

        let corrected = V3ObsRequestRow {
            request_key: first_key.clone(),
            event_type: V3ObsEventType::Completed.as_str().to_string(),
            started_epoch_ms: 10,
            updated_epoch_ms: 30,
            finished_epoch_ms: Some(30),
            scope: scope(4444),
            result: Some("success".to_string()),
            meta: provider_meta("r-capacity-first", "p1-corrected"),
            usage: Some(V3ObsUsageSummary {
                input_tokens: Some(3),
                output_tokens: Some(4),
                total_tokens: Some(7),
                ..Default::default()
            }),
            ..Default::default()
        };
        writer.enqueue(corrected, None);
        writer
            .flush()
            .expect("same-key correction must still persist");
        drop(writer);
        spawned.join().expect("normal writer shutdown");

        let read = v3_webui_observability_read_provider_usage(&records).unwrap();
        let read_with_limits =
            v3_webui_observability_read_provider_usage_with_limits(&records, limits).unwrap();
        assert_eq!(read.facts.len(), read_with_limits.facts.len());
        let coverage = read.coverage_for(4444).expect("listener coverage");
        assert!(coverage.detail_incomplete);
        assert!(coverage
            .gaps
            .iter()
            .any(|gap| gap == "provider_usage_fact_capacity_keys"));
        let fact = read
            .facts
            .iter()
            .find(|fact| fact.request_key == first_key)
            .expect("corrected fact");
        assert_eq!(fact.provider_id.as_deref(), Some("p1-corrected"));
        assert_eq!(
            fact.usage
                .as_ref()
                .and_then(|usage| usage.get("input_tokens"))
                .and_then(serde_json::Value::as_u64),
            Some(3)
        );
        assert!(!v3_provider_usage_read_generation(&records).unwrap().open);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn provider_usage_unstable_attempt_ordinal_does_not_overwrite_terminal_fact() {
        let dir = isolated_store("ambiguous-attempt");
        let records = dir.join("records.jsonl");
        std::fs::create_dir_all(&dir).unwrap();
        let key = build_v3_obs_request_key(4444, "r-ambiguous");
        let terminal = V3ProviderUsageFact {
            listener_id: 4444,
            request_key: key.clone(),
            attempt_ordinal: None,
            request_started_epoch_ms: 10,
            result: V3ProviderUsageFactResult::Success,
            provider_id: Some("p-terminal".to_string()),
            usage: Some(serde_json::json!({"input_tokens": 4})),
            gaps: Vec::new(),
        };
        routecodex_v3_debug::v3_provider_usage_append_fact(&records, terminal).unwrap();
        let ambiguous = V3ProviderUsageFact {
            listener_id: 4444,
            request_key: key.clone(),
            attempt_ordinal: None,
            request_started_epoch_ms: 10,
            result: V3ProviderUsageFactResult::FailedAttempt,
            provider_id: Some("p-attempt".to_string()),
            usage: None,
            gaps: vec!["missing_attempt_ordinal".to_string()],
        };
        routecodex_v3_debug::v3_provider_usage_append_fact(&records, ambiguous).unwrap();
        let read = v3_webui_observability_read_provider_usage(&records).unwrap();
        assert_eq!(read.facts.len(), 2);
        let terminal = read
            .facts
            .iter()
            .find(|fact| fact.result == V3ProviderUsageFactResult::Success)
            .expect("terminal fact");
        assert_eq!(terminal.provider_id.as_deref(), Some("p-terminal"));
        let attempt = read
            .facts
            .iter()
            .find(|fact| fact.result == V3ProviderUsageFactResult::FailedAttempt)
            .expect("unstable attempt fact");
        assert_eq!(attempt.provider_id.as_deref(), Some("p-attempt"));
        assert!(attempt
            .gaps
            .iter()
            .any(|gap| gap == "missing_attempt_ordinal"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn provider_usage_missing_request_started_is_a_visible_gap() {
        let dir = isolated_store("missing-start");
        let records = dir.join("records.jsonl");
        std::fs::create_dir_all(&dir).unwrap();
        let row = serde_json::json!({
            "request_key": "4444:r-missing-start",
            "event_type": "request.completed",
            "scope": {"port": 4444},
            "result": "success",
            "meta": {"provider_id": "p1"},
            "usage": {"input_tokens": 1, "output_tokens": 1}
        });
        routecodex_v3_debug::v3_provider_usage_persist_before_detail(&records, &row, None, true)
            .unwrap();
        let read = v3_webui_observability_read_provider_usage(&records).unwrap();
        assert!(read.facts[0]
            .gaps
            .iter()
            .any(|gap| gap == "missing_request_started"));
        let _ = std::fs::remove_dir_all(dir);
    }
}
