use super::*;
use routecodex_v3_config::internal::v3_observability_max_record_bytes;
use serde_json::json;

// Test-only fence at the last coverage publication of a closing generation.
//
// The owner writes coverage before it publishes the closed generation, so this
// fence runs between both writes and lets a test observe the generation file
// while the last coverage write is still outstanding.
thread_local! {
    static V3_PROVIDER_USAGE_COVERAGE_BEFORE_CLOSE: std::cell::RefCell<Option<Box<dyn FnMut()>>> =
        const { std::cell::RefCell::new(None) };
    static V3_PROVIDER_USAGE_CLOSING_COVERAGE_DEPTH: std::cell::Cell<u32> =
        const { std::cell::Cell::new(0) };
}

pub(super) fn install_coverage_before_close_fence(fence: Box<dyn FnMut()>) {
    V3_PROVIDER_USAGE_COVERAGE_BEFORE_CLOSE.with(|slot| *slot.borrow_mut() = Some(fence));
}

/// Marks the coverage write that belongs to a closing generation.
pub(super) fn enter_closing_coverage() {
    V3_PROVIDER_USAGE_CLOSING_COVERAGE_DEPTH.with(|depth| depth.set(depth.get() + 1));
}

pub(super) fn leave_closing_coverage() {
    V3_PROVIDER_USAGE_CLOSING_COVERAGE_DEPTH.with(|depth| depth.set(depth.get().saturating_sub(1)));
}

/// Runs the fence at the single coverage publication point of a closing
/// generation, so the closed state stays unpublished while the writer is parked.
pub(super) fn run_coverage_before_close_fence() {
    if V3_PROVIDER_USAGE_CLOSING_COVERAGE_DEPTH.with(std::cell::Cell::get) == 0 {
        return;
    }
    V3_PROVIDER_USAGE_COVERAGE_BEFORE_CLOSE.with(|slot| {
        if let Some(fence) = slot.borrow_mut().as_mut() {
            fence();
        }
    });
}

fn temp_dir(label: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("v3-obs-io-test-{label}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Owned directory for a test that needs exclusive control of a companion
/// state path. The name carries a per-process serial so no sibling test can
/// share the directory.
fn owned_temp_dir(label: &str) -> std::path::PathBuf {
    static NEXT_SERIAL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let serial = NEXT_SERIAL.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!(
        "v3-obs-io-owned-{label}-{}-{serial}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn append_then_read_roundtrip() {
    let dir = temp_dir("roundtrip");
    let path = dir.join("records.jsonl");
    let row1 = json!({"request_key": "4444:r1", "event_type": "request.started"});
    let row2 = json!({"request_key": "4444:r2", "event_type": "request.completed"});
    v3_webui_observability_append_row(&path, &row1).unwrap();
    v3_webui_observability_append_row(&path, &row2).unwrap();
    let rows = v3_webui_observability_read_rows(&path).unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(
        rows[0].get("request_key").and_then(Value::as_str),
        Some("4444:r1")
    );
    assert_eq!(
        rows[1].get("request_key").and_then(Value::as_str),
        Some("4444:r2")
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn read_missing_file_ok() {
    let path = std::path::Path::new("/nonexistent/this/file/does/not/exist.jsonl");
    assert!(v3_webui_observability_read_rows(path).unwrap().is_empty());
    assert!(v3_webui_observability_read_raw_rows(path)
        .unwrap()
        .is_empty());
}

#[test]
fn unsupported_schema_rejected() {
    let dir = temp_dir("unsupported");
    let path = dir.join("records-bad.jsonl");
    std::fs::write(&path, "{\"schema_version\":99,\"row\":{}}\n").unwrap();
    let error = v3_webui_observability_read_rows(&path).unwrap_err();
    assert!(format!("{error}").contains("unsupported schema"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn missing_row_field_rejected() {
    let dir = temp_dir("missing-row");
    let path = dir.join("records-norow.jsonl");
    std::fs::write(&path, "{\"schema_version\":1}\n").unwrap();
    let error = v3_webui_observability_read_rows(&path).unwrap_err();
    assert!(format!("{error}").contains("no row"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn read_folds_lifecycle_rows_by_request_key() {
    let dir = temp_dir("fold");
    let path = dir.join("records-fold.jsonl");
    v3_webui_observability_append_row(
        &path,
        &json!({"request_key": "r1", "event_type": "request.started", "attempts": 0}),
    )
    .unwrap();
    v3_webui_observability_append_row(
            &path,
            &json!({"request_key": "r1", "event_type": "request.provider_attempt_failed", "attempts": 1}),
        )
        .unwrap();
    v3_webui_observability_append_row(
            &path,
            &json!({"request_key": "r1", "event_type": "request.completed", "attempts": 1, "result": "success"}),
        )
        .unwrap();
    v3_webui_observability_append_row(
        &path,
        &json!({"request_key": "r2", "event_type": "request.started", "attempts": 0}),
    )
    .unwrap();
    let rows = v3_webui_observability_read_rows(&path).unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(
        rows[0].get("request_key").and_then(Value::as_str),
        Some("r1")
    );
    assert_eq!(
        rows[0].get("event_type").and_then(Value::as_str),
        Some("request.completed")
    );
    assert_eq!(
        rows[0].get("result").and_then(Value::as_str),
        Some("success")
    );
    assert_eq!(
        rows[1].get("request_key").and_then(Value::as_str),
        Some("r2")
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn raw_reader_preserves_provider_attempt_failure_rows() {
    let dir = temp_dir("raw-attempt");
    let path = dir.join("records-attempt.jsonl");
    v3_webui_observability_append_row(
        &path,
        &json!({
            "request_key": "r1",
            "event_type": "request.started",
            "started_epoch_ms": 1,
            "updated_epoch_ms": 1
        }),
    )
    .unwrap();
    v3_webui_observability_append_row(
        &path,
        &json!({
            "request_key": "r1",
            "event_type": "request.provider_attempt_failed",
            "started_epoch_ms": 1,
            "updated_epoch_ms": 2,
            "meta": {"provider_status": 502}
        }),
    )
    .unwrap();
    v3_webui_observability_append_row(
        &path,
        &json!({
            "request_key": "r1",
            "event_type": "request.completed",
            "started_epoch_ms": 1,
            "updated_epoch_ms": 3,
            "result": "success"
        }),
    )
    .unwrap();

    let folded = v3_webui_observability_read_rows(&path).unwrap();
    assert_eq!(folded.len(), 1);
    assert_eq!(
        folded[0].get("event_type").and_then(Value::as_str),
        Some("request.completed")
    );

    let raw = v3_webui_observability_read_raw_rows(&path).unwrap();
    assert_eq!(raw.len(), 3);
    assert_eq!(
        raw[1].get("event_type").and_then(Value::as_str),
        Some("request.provider_attempt_failed")
    );
    assert_eq!(
        raw[1]
            .get("meta")
            .and_then(|meta| meta.get("provider_status"))
            .and_then(Value::as_u64),
        Some(502)
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn append_rejects_record_over_internal_limit() {
    let dir = temp_dir("too-large");
    let path = dir.join("records-too-large.jsonl");
    let row = json!({
        "request_key": "r1",
        "payload": "x".repeat((v3_observability_max_record_bytes() as usize) + 1),
    });
    let error = v3_webui_observability_append_row(&path, &row).unwrap_err();
    assert!(format!("{error}").contains("limit"));
    assert!(!path.exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn bounded_startup_read_keeps_only_the_most_recent_request_rows() {
    let dir = temp_dir("bounded-startup");
    let path = dir.join("records-bounded.jsonl");
    for request_key in ["r1", "r2", "r3"] {
        v3_webui_observability_append_row(
            &path,
            &json!({
                "request_key": request_key,
                "event_type": "request.completed",
                "result": "success"
            }),
        )
        .unwrap();
    }

    let rows = v3_webui_observability_read_rows_bounded(&path, 2).unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(
        rows[0].get("request_key").and_then(Value::as_str),
        Some("r2")
    );
    assert_eq!(
        rows[1].get("request_key").and_then(Value::as_str),
        Some("r3")
    );
    let _ = std::fs::remove_dir_all(&dir);
}

fn usage_fact(
    request_key: &str,
    started_epoch_ms: u64,
    result: V3ProviderUsageFactResult,
    provider_id: Option<&str>,
    gaps: Vec<&str>,
) -> V3ProviderUsageFact {
    V3ProviderUsageFact {
        listener_id: 4444,
        request_key: request_key.to_string(),
        attempt_ordinal: None,
        request_started_epoch_ms: started_epoch_ms,
        result,
        provider_id: provider_id.map(str::to_string),
        usage: (result == V3ProviderUsageFactResult::Success)
            .then(|| json!({"input_tokens": started_epoch_ms, "output_tokens": 1})),
        gaps: gaps.into_iter().map(str::to_string).collect(),
    }
}

fn usage_request_fact(
    request_key: &str,
    started_epoch_ms: u64,
    result: V3ProviderUsageFactResult,
    provider_id: Option<&str>,
    gaps: Vec<&str>,
) -> V3ProviderUsageFact {
    V3ProviderUsageFact {
        listener_id: 4444,
        request_key: request_key.to_string(),
        attempt_ordinal: None,
        request_started_epoch_ms: started_epoch_ms,
        result,
        provider_id: provider_id.map(str::to_string),
        usage: (result == V3ProviderUsageFactResult::Success)
            .then(|| json!({"input_tokens": started_epoch_ms, "output_tokens": 1})),
        gaps: gaps.into_iter().map(str::to_string).collect(),
    }
}

fn bounded_limits(
    latest_encoded_fact_bytes: u64,
    max_facts: usize,
    physical_fact_log_bytes: u64,
    complete_fact_bytes: u64,
) -> V3ProviderUsagePersistenceLimits {
    V3ProviderUsagePersistenceLimits {
        latest_encoded_fact_bytes,
        max_facts,
        physical_fact_log_bytes,
        complete_fact_bytes,
        companion_state_bytes: 64 * 1024,
    }
}

fn jsonl_line_count(path: &Path) -> usize {
    fs::read(path)
        .unwrap()
        .split(|byte| *byte == b'\n')
        .filter(|line| !line.is_empty())
        .count()
}

#[test]
fn provider_usage_default_budget_keeps_and_extends_history_over_legacy_limits() {
    const PREEXISTING_FACTS: usize = 100_001;
    let dir = temp_dir("usage-default-budget");
    let path = dir.join("records.jsonl");
    let run = (|| -> Result<_, Box<dyn std::error::Error>> {
        let facts_path = v3_provider_usage_facts_path(&path);
        let mut fixture = BufWriter::new(fs::File::create(&facts_path)?);
        let key_suffix = "x".repeat(560);
        for ordinal in 0..PREEXISTING_FACTS {
            let fact = usage_fact(
                &format!("4444:{ordinal:06}:{key_suffix}"),
                1,
                V3ProviderUsageFactResult::Success,
                Some("p-existing"),
                Vec::new(),
            );
            fixture.write_all(&provider_usage_fact_line(&fact)?)?;
            fixture.write_all(b"\n")?;
        }
        fixture.flush()?;
        drop(fixture);
        let seeded_bytes = fs::metadata(&facts_path)?.len();
        let mut store = V3ProviderUsagePersistenceStore::open(&path)?;
        let new_fact = usage_fact(
            "4444:new-after-legacy-capacity",
            2,
            V3ProviderUsageFactResult::Success,
            Some("p-new"),
            Vec::new(),
        );
        store.append_fact(new_fact.clone())?;
        store.close_generation()?;
        drop(store);
        let read = v3_webui_observability_read_provider_usage(&path)?;
        Ok((seeded_bytes, new_fact, read))
    })();
    fs::remove_dir_all(dir).unwrap();
    let (seeded_bytes, new_fact, read) = run.unwrap();
    assert!(seeded_bytes > 64 * 1024 * 1024);
    assert_eq!(read.facts.len(), PREEXISTING_FACTS + 1);
    assert_eq!(
        read.facts
            .iter()
            .filter(|fact| fact.provider_id.as_deref() == Some("p-existing"))
            .count(),
        PREEXISTING_FACTS
    );
    assert!(read.facts.contains(&new_fact));
    assert_eq!(
        V3ProviderUsagePersistenceLimits::default().latest_encoded_fact_bytes,
        640 * 1024 * 1024
    );
}

#[test]
fn gap_only_update_preserves_the_terminal_fact() {
    let dir = temp_dir("usage-gap-only");
    let path = dir.join("records.jsonl");
    v3_provider_usage_append_fact(
        &path,
        usage_fact(
            "4444:r-gap",
            10,
            V3ProviderUsageFactResult::Success,
            Some("p-terminal"),
            Vec::new(),
        ),
    )
    .unwrap();
    v3_provider_usage_append_fact(
        &path,
        usage_fact(
            "4444:r-gap",
            0,
            V3ProviderUsageFactResult::Unknown,
            None,
            vec!["queue_rejected"],
        ),
    )
    .unwrap();

    let read = v3_webui_observability_read_provider_usage(&path).unwrap();
    let fact = read
        .facts
        .iter()
        .find(|fact| fact.request_key == "4444:r-gap")
        .unwrap();
    assert_eq!(fact.result, V3ProviderUsageFactResult::Success);
    assert_eq!(fact.provider_id.as_deref(), Some("p-terminal"));
    assert!(fact.gaps.iter().any(|gap| gap == "queue_rejected"));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn new_terminal_fact_corrects_provider_and_usage() {
    let dir = temp_dir("usage-corrected");
    let path = dir.join("records.jsonl");
    v3_provider_usage_append_fact(
        &path,
        usage_fact(
            "4444:r-corrected",
            10,
            V3ProviderUsageFactResult::Success,
            Some("p-old"),
            Vec::new(),
        ),
    )
    .unwrap();
    let mut corrected = usage_fact(
        "4444:r-corrected",
        20,
        V3ProviderUsageFactResult::Success,
        Some("p-new"),
        Vec::new(),
    );
    corrected.usage = Some(json!({"input_tokens": 50, "output_tokens": 5}));
    v3_provider_usage_append_fact(&path, corrected).unwrap();

    let read = v3_webui_observability_read_provider_usage(&path).unwrap();
    let fact = read
        .facts
        .iter()
        .find(|fact| fact.request_key == "4444:r-corrected")
        .unwrap();
    assert_eq!(fact.provider_id.as_deref(), Some("p-new"));
    assert_eq!(
        fact.usage
            .as_ref()
            .and_then(|usage| usage.get("input_tokens"))
            .and_then(Value::as_u64),
        Some(50)
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn stale_detail_backfill_cannot_replace_a_durable_terminal_fact() {
    let dir = temp_dir("usage-stale-detail");
    let path = dir.join("records.jsonl");
    let mut store = V3ProviderUsagePersistenceStore::open(&path).unwrap();
    store
        .append_fact(usage_fact(
            "4444:r-durable",
            10,
            V3ProviderUsageFactResult::Success,
            Some("p-durable"),
            Vec::new(),
        ))
        .unwrap();
    store.close_generation().unwrap();
    drop(store);
    v3_webui_observability_append_row(
        &path,
        &json!({
            "request_key": "4444:r-durable",
            "event_type": "request.completed",
            "started_epoch_ms": 1,
            "scope": {"port": 4444},
            "result": "success",
            "meta": {"provider_id": "p-stale"},
            "usage": {"input_tokens": 999, "output_tokens": 999}
        }),
    )
    .unwrap();
    let mut restarted = V3ProviderUsagePersistenceStore::open(&path).unwrap();
    restarted.backfill_detail().unwrap();

    let read = v3_webui_observability_read_provider_usage(&path).unwrap();
    let fact = read
        .facts
        .iter()
        .find(|fact| fact.request_key == "4444:r-durable")
        .unwrap();
    assert_eq!(fact.provider_id.as_deref(), Some("p-durable"));
    assert_eq!(
        fact.usage
            .as_ref()
            .and_then(|usage| usage.get("input_tokens"))
            .and_then(Value::as_u64),
        Some(10)
    );
    restarted.close_generation().unwrap();
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn append_uses_in_memory_facts_without_rescanning_accumulated_history() {
    let dir = temp_dir("usage-incremental");
    let path = dir.join("records.jsonl");
    let mut store = V3ProviderUsagePersistenceStore::open(&path).unwrap();
    store
        .append_fact(usage_fact(
            "4444:r-incremental",
            10,
            V3ProviderUsageFactResult::Success,
            Some("p-old"),
            vec!["historical_gap"],
        ))
        .unwrap();
    fs::write(v3_provider_usage_facts_path(&path), []).unwrap();
    store
        .append_fact(usage_fact(
            "4444:r-incremental",
            20,
            V3ProviderUsageFactResult::Success,
            Some("p-new"),
            Vec::new(),
        ))
        .unwrap();

    let read = v3_webui_observability_read_provider_usage(&path).unwrap();
    let fact = read
        .facts
        .iter()
        .find(|fact| fact.request_key == "4444:r-incremental")
        .unwrap();
    assert_eq!(fact.provider_id.as_deref(), Some("p-new"));
    assert!(fact.gaps.iter().any(|gap| gap == "historical_gap"));
    store.close_generation().unwrap();
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn provider_usage_repeat_revision_bound() {
    use std::os::unix::fs::MetadataExt;

    let dir = temp_dir("usage-repeat-bound");
    let path = dir.join("records.jsonl");
    let facts_path = v3_provider_usage_facts_path(&path);
    let mut store = V3ProviderUsagePersistenceStore::open(&path).unwrap();
    store
        .append_fact(usage_request_fact(
            "4444:r-repeat",
            10,
            V3ProviderUsageFactResult::Success,
            Some("p1"),
            Vec::new(),
        ))
        .unwrap();
    store.close_generation().unwrap();
    drop(store);
    let replay_length = fs::metadata(&facts_path).unwrap().len();

    let limits = bounded_limits(4_096, 64, 8_192, 8_192);
    let mut store = V3ProviderUsagePersistenceStore::open_with_limits(&path, limits).unwrap();
    let replay_inode = fs::metadata(&facts_path).unwrap().ino();
    store
        .append_fact(usage_request_fact(
            "4444:r-repeat",
            10,
            V3ProviderUsageFactResult::Success,
            Some("p1"),
            Vec::new(),
        ))
        .unwrap();
    assert_eq!(fs::metadata(&facts_path).unwrap().len(), replay_length);
    assert_eq!(fs::metadata(&facts_path).unwrap().ino(), replay_inode);

    let inode = fs::metadata(&facts_path).unwrap().ino();
    for index in 0..2 {
        store
            .append_fact(usage_request_fact(
                &format!("4444:r-insert-{index}"),
                20 + index,
                V3ProviderUsageFactResult::Success,
                Some("p-insert"),
                Vec::new(),
            ))
            .unwrap();
        assert_eq!(
            fs::metadata(&facts_path).unwrap().ino(),
            inode,
            "ordinary unique inserts must not replace the fact log"
        );
    }

    store
        .append_fact(usage_request_fact(
            "4444:r-repeat",
            11,
            V3ProviderUsageFactResult::Success,
            Some("p2"),
            Vec::new(),
        ))
        .unwrap();
    for index in 0..8 {
        store
            .append_fact(usage_request_fact(
                "4444:r-repeat",
                11 + index,
                V3ProviderUsageFactResult::Success,
                Some(&format!("p3-{index}")),
                Vec::new(),
            ))
            .unwrap();
    }
    store
        .append_fact(usage_request_fact(
            "4444:r-repeat",
            12,
            V3ProviderUsageFactResult::Success,
            Some("p3"),
            Vec::new(),
        ))
        .unwrap();
    store
        .append_fact(usage_request_fact(
            "4444:r-repeat",
            0,
            V3ProviderUsageFactResult::Unknown,
            None,
            vec!["queue_rejected"],
        ))
        .unwrap();
    let read_before_restart =
        v3_webui_observability_read_provider_usage_with_limits(&path, limits).unwrap();
    assert!(read_before_restart
        .latest_facts()
        .get("request:4444:4444:r-repeat:")
        .unwrap()
        .gaps
        .iter()
        .any(|gap| gap == "queue_rejected"));
    assert!(
        jsonl_line_count(&facts_path) <= 16,
        "replayed and revised facts must remain within the bounded test log"
    );
    assert!(
        fs::metadata(&facts_path).unwrap().len() <= limits.physical_fact_log_bytes,
        "the fact log must remain within its physical limit"
    );
    store.close_generation().unwrap();
    drop(store);

    let restarted = V3ProviderUsagePersistenceStore::open_with_limits(&path, limits).unwrap();
    let read = v3_webui_observability_read_provider_usage_with_limits(&path, limits).unwrap();
    assert_eq!(read.facts.len(), 3);
    let fact = read
        .facts
        .iter()
        .find(|fact| fact.request_key == "4444:r-repeat")
        .unwrap();
    assert_eq!(fact.provider_id.as_deref(), Some("p3"));
    assert_eq!(fact.request_started_epoch_ms, 10);
    assert!(fact.gaps.iter().any(|gap| gap == "queue_rejected"));
    drop(restarted);
    let _ = fs::remove_dir_all(dir);
}

#[cfg(unix)]
#[test]
fn provider_usage_changed_revision_appends_until_physical_cap_then_compacts_atomically() {
    use std::os::unix::fs::MetadataExt;

    let dir = temp_dir("usage-changed-revision-cap");
    let path = dir.join("records.jsonl");
    let facts_path = v3_provider_usage_facts_path(&path);
    let limits = bounded_limits(32_768, 64, 4_096, 1_024);
    let mut store = V3ProviderUsagePersistenceStore::open_with_limits(&path, limits).unwrap();
    store
        .append_fact(usage_fact(
            "4444:r-stable",
            10,
            V3ProviderUsageFactResult::Success,
            Some("p-stable"),
            Vec::new(),
        ))
        .unwrap();
    store
        .append_fact(usage_fact(
            "4444:r-changing",
            20,
            V3ProviderUsageFactResult::Success,
            Some("p-v0"),
            Vec::new(),
        ))
        .unwrap();
    let inode_before_changes = fs::metadata(&facts_path).unwrap().ino();

    store
        .append_fact(usage_fact(
            "4444:r-changing",
            21,
            V3ProviderUsageFactResult::Success,
            Some("p-v1"),
            Vec::new(),
        ))
        .unwrap();
    assert_eq!(
        fs::metadata(&facts_path).unwrap().ino(),
        inode_before_changes,
        "a changed revision below the physical cap must append without replacement"
    );

    let mut compacted_lines = None;
    for index in 2..32 {
        store
            .append_fact(usage_fact(
                "4444:r-changing",
                20 + index,
                V3ProviderUsageFactResult::Success,
                Some(&format!("p-v{index}-{}", "x".repeat(64))),
                Vec::new(),
            ))
            .unwrap();
        if fs::metadata(&facts_path).unwrap().ino() != inode_before_changes {
            compacted_lines = Some(jsonl_line_count(&facts_path));
            break;
        }
    }
    assert!(
        compacted_lines.is_some(),
        "crossing the physical cap must replace the log"
    );
    assert_eq!(
        compacted_lines,
        Some(3),
        "compaction retains current stable keys and then appends the accepted revision"
    );
    assert!(fs::metadata(&facts_path).unwrap().len() <= limits.physical_fact_log_bytes);
    assert!(
        !provider_usage_facts_temp_path(&facts_path).exists(),
        "atomic compaction leaves no temporary replacement file"
    );

    store.close_generation().unwrap();
    drop(store);
    let restarted = V3ProviderUsagePersistenceStore::open_with_limits(&path, limits).unwrap();
    let read = v3_webui_observability_read_provider_usage_with_limits(&path, limits).unwrap();
    assert_eq!(read.facts.len(), 2);
    let changed = read
        .facts
        .iter()
        .find(|fact| fact.request_key == "4444:r-changing")
        .expect("latest changed fact");
    assert!(changed
        .provider_id
        .as_deref()
        .is_some_and(|provider_id| provider_id.starts_with("p-v")));
    let stable = read
        .facts
        .iter()
        .find(|fact| fact.request_key == "4444:r-stable")
        .expect("unrelated stable fact");
    assert_eq!(stable.provider_id.as_deref(), Some("p-stable"));
    drop(restarted);
    let _ = fs::remove_dir_all(dir);
}

#[cfg(unix)]
#[test]
fn provider_usage_facts_reload_after_post_rename_sync_failure_and_clean_orphan_temp() {
    use std::os::unix::fs::MetadataExt;

    let dir = temp_dir("usage-post-rename");
    let path = dir.join("records.jsonl");
    let facts_path = v3_provider_usage_facts_path(&path);
    let temp_path = provider_usage_facts_temp_path(&facts_path);
    fs::write(&temp_path, b"orphan").unwrap();
    let limits = bounded_limits(8_192, 64, 2_048, 1_024);
    let mut store = V3ProviderUsagePersistenceStore::open_with_limits(&path, limits).unwrap();
    assert!(
        !temp_path.exists(),
        "open cleans only its own fact temp file"
    );

    for index in 0..2 {
        store
            .append_fact(usage_fact(
                &format!("4444:r-post-rename-{index}"),
                10 + index,
                V3ProviderUsageFactResult::Success,
                Some(&format!("p-old-{}", "x".repeat(64))),
                Vec::new(),
            ))
            .unwrap();
    }
    let original_log = fs::read(&facts_path).unwrap();
    let inode_before = fs::metadata(&facts_path).unwrap().ino();
    set_provider_usage_facts_post_rename_failure();
    let error = store.compact_provider_usage_facts().unwrap_err();
    assert!(format!("{error}").contains("post-rename"));
    store
        .append_fact(usage_fact(
            "4444:r-post-rename-0",
            20,
            V3ProviderUsageFactResult::Success,
            Some(&format!("p-new-{}", "x".repeat(64))),
            Vec::new(),
        ))
        .unwrap();
    assert_ne!(
        fs::metadata(&facts_path).unwrap().ino(),
        inode_before,
        "rename commits the compacted file before the injected sync failure"
    );
    assert_ne!(
        fs::read(&facts_path).unwrap(),
        original_log,
        "the reopened store must continue from the renamed compacted facts"
    );
    assert!(!temp_path.exists());

    store
        .append_fact(usage_fact(
            "4444:r-post-rename-after",
            30,
            V3ProviderUsageFactResult::Success,
            Some(&format!("p-after-{}", "x".repeat(64))),
            Vec::new(),
        ))
        .unwrap();
    let read = v3_webui_observability_read_provider_usage_with_limits(&path, limits).unwrap();
    assert_eq!(read.facts.len(), 3);
    assert!(read.facts.iter().any(|fact| {
        fact.request_key == "4444:r-post-rename-0"
            && fact
                .provider_id
                .as_deref()
                .is_some_and(|provider_id| provider_id.starts_with("p-new-"))
    }));
    store.close_generation().unwrap();
    drop(store);
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn provider_usage_unique_fact_cap_is_explicit() {
    let dir = temp_dir("usage-unique-cap");
    let path = dir.join("records.jsonl");
    let facts_path = v3_provider_usage_facts_path(&path);
    let limits = bounded_limits(8_192, 1, 8_192, 8_192);
    let mut store = V3ProviderUsagePersistenceStore::open_with_limits(&path, limits).unwrap();
    store
        .append_fact(usage_fact(
            "4444:r-first",
            10,
            V3ProviderUsageFactResult::Success,
            Some("p1"),
            Vec::new(),
        ))
        .unwrap();
    let one_line_length = fs::metadata(&facts_path).unwrap().len();

    let error = store
        .append_fact(usage_fact(
            "4444:r-second",
            20,
            V3ProviderUsageFactResult::Success,
            Some("p2"),
            Vec::new(),
        ))
        .unwrap_err();
    assert!(matches!(
        error,
        V3WebuiObservabilityStoreError::ProviderUsageCapacity {
            reason: V3ProviderUsageCapacityReason::FactKeys,
        }
    ));
    assert_eq!(fs::metadata(&facts_path).unwrap().len(), one_line_length);
    assert_eq!(jsonl_line_count(&facts_path), 1);
    assert!(
        v3_webui_observability_read_provider_usage_with_limits(&path, limits)
            .unwrap()
            .coverage_for(4444)
            .unwrap()
            .gaps
            .iter()
            .any(|gap| gap == "provider_usage_fact_capacity_keys")
    );
    store.close_generation().unwrap();
    drop(store);

    let mut restarted = V3ProviderUsagePersistenceStore::open_with_limits(&path, limits).unwrap();
    let error = restarted
        .append_fact(usage_fact(
            "4444:r-third",
            30,
            V3ProviderUsageFactResult::Success,
            Some("p3"),
            Vec::new(),
        ))
        .unwrap_err();
    assert!(matches!(
        error,
        V3WebuiObservabilityStoreError::ProviderUsageCapacity {
            reason: V3ProviderUsageCapacityReason::FactKeys,
        }
    ));
    restarted
        .append_fact(usage_fact(
            "4444:r-first",
            40,
            V3ProviderUsageFactResult::Success,
            Some("p1-corrected"),
            Vec::new(),
        ))
        .unwrap();
    let read = v3_webui_observability_read_provider_usage_with_limits(&path, limits).unwrap();
    assert_eq!(read.facts.len(), 1);
    assert_eq!(read.facts[0].provider_id.as_deref(), Some("p1-corrected"));
    assert!(read
        .coverage_for(4444)
        .unwrap()
        .gaps
        .iter()
        .any(|gap| gap == "provider_usage_fact_capacity_keys"));
    restarted.close_generation().unwrap();
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn provider_usage_store_open_recovers_oversubscribed_latest_facts_losslessly() {
    let dir = temp_dir("usage-latest-recovery");
    let path = dir.join("records.jsonl");
    let facts_path = v3_provider_usage_facts_path(&path);
    let roomy_limits = bounded_limits(65_536, 64, 8_192, 4_096);
    let mut store = V3ProviderUsagePersistenceStore::open_with_limits(&path, roomy_limits).unwrap();
    store.ensure_statistics_coverage(4444, 10).unwrap();
    for (request_key, provider_id) in [
        ("4444:r-latest-over-a", "p-latest-over-a"),
        ("4444:r-latest-over-b", "p-latest-over-b"),
    ] {
        store
            .append_fact(usage_fact(
                request_key,
                10,
                V3ProviderUsageFactResult::Success,
                Some(&format!("{provider_id}-{}", "x".repeat(256))),
                Vec::new(),
            ))
            .unwrap();
    }
    store.close_generation().unwrap();
    drop(store);

    let encoded_latest_bytes = fs::read(&facts_path).unwrap().len() as u64;
    assert!(encoded_latest_bytes < roomy_limits.physical_fact_log_bytes);
    let constrained_limits = bounded_limits(
        encoded_latest_bytes - 1,
        64,
        roomy_limits.physical_fact_log_bytes,
        4_096,
    );
    let mut recovered =
        V3ProviderUsagePersistenceStore::open_with_limits(&path, constrained_limits)
            .expect("an existing lossless latest-fact set must remain replayable");
    assert_eq!(recovered.facts.len(), 2);
    for (request_key, provider_id) in [
        ("4444:r-latest-over-a", "p-latest-over-a"),
        ("4444:r-latest-over-b", "p-latest-over-b"),
    ] {
        assert!(
            recovered.facts[format!("request:4444:{request_key}:").as_str()]
                .provider_id
                .as_deref()
                .is_some_and(|value| value.starts_with(provider_id))
        );
    }
    assert!(recovered.latest_encoded_bytes > constrained_limits.latest_encoded_fact_bytes);
    let coverage = recovered.coverage.get(&4444).expect("listener coverage");
    assert!(coverage.detail_incomplete);
    assert!(coverage
        .gaps
        .iter()
        .any(|gap| gap == "provider_usage_fact_capacity_latest_recovered"));

    recovered
        .append_fact(usage_fact(
            "4444:r-latest-over-a",
            11,
            V3ProviderUsageFactResult::Success,
            Some(&format!("p-latest-over-b-{}", "x".repeat(256))),
            Vec::new(),
        ))
        .expect("an equal-size correction must remain writable while over capacity");
    assert_eq!(
        recovered.facts["request:4444:4444:r-latest-over-a:"]
            .provider_id
            .as_deref(),
        Some(format!("p-latest-over-b-{}", "x".repeat(256)).as_str())
    );
    assert!(recovered.latest_encoded_bytes > constrained_limits.latest_encoded_fact_bytes);

    let error = recovered
        .append_fact(usage_fact(
            "4444:r-latest-over-a",
            11,
            V3ProviderUsageFactResult::Success,
            Some(&format!("p-latest-over-growth-{}", "x".repeat(512))),
            Vec::new(),
        ))
        .unwrap_err();
    assert!(matches!(
        error,
        V3WebuiObservabilityStoreError::ProviderUsageCapacity {
            reason: V3ProviderUsageCapacityReason::LatestFactBytes,
        }
    ));
    assert_eq!(
        recovered.facts["request:4444:4444:r-latest-over-a:"]
            .provider_id
            .as_deref(),
        Some(format!("p-latest-over-b-{}", "x".repeat(256)).as_str())
    );

    let error = recovered
        .append_fact(usage_fact(
            "4444:r-latest-over-c",
            12,
            V3ProviderUsageFactResult::Success,
            Some("p-new"),
            Vec::new(),
        ))
        .unwrap_err();
    assert!(matches!(
        error,
        V3WebuiObservabilityStoreError::ProviderUsageCapacity {
            reason: V3ProviderUsageCapacityReason::LatestFactBytes,
        }
    ));
    assert!(!recovered
        .facts
        .contains_key("request:4444:4444:r-latest-over-c:"));
    assert!(recovered
        .coverage
        .get(&4444)
        .unwrap()
        .gaps
        .iter()
        .any(|gap| gap == "provider_usage_fact_capacity_latest"));

    recovered
        .append_fact(usage_fact(
            "4444:r-latest-over-a",
            11,
            V3ProviderUsageFactResult::Success,
            Some("p-a-short"),
            Vec::new(),
        ))
        .expect("a reducing correction must restore normal admission");
    assert!(recovered.latest_encoded_bytes <= constrained_limits.latest_encoded_fact_bytes);
    recovered
        .append_fact(usage_fact(
            "4444:r-latest-over-c",
            12,
            V3ProviderUsageFactResult::Success,
            Some("p-new"),
            Vec::new(),
        ))
        .expect("new growth must be admitted after the snapshot returns below capacity");
    recovered.close_generation().unwrap();
    drop(recovered);

    let reopened =
        V3ProviderUsagePersistenceStore::open_with_limits(&path, constrained_limits).unwrap();
    assert_eq!(reopened.facts.len(), 3);
    assert_eq!(
        reopened.facts["request:4444:4444:r-latest-over-a:"]
            .provider_id
            .as_deref(),
        Some("p-a-short")
    );
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn provider_usage_recovery_accepts_non_growing_replacement_at_physical_cap() {
    let dir = temp_dir("usage-latest-physical-cap");
    let path = dir.join("records.jsonl");
    let facts_path = v3_provider_usage_facts_path(&path);
    let roomy_limits = bounded_limits(65_536, 64, 65_536, 4_096);
    let mut store = V3ProviderUsagePersistenceStore::open_with_limits(&path, roomy_limits).unwrap();
    for (request_key, provider_id) in [
        ("4444:r-physical-a", "p-physical-a"),
        ("4444:r-physical-b", "p-physical-b"),
    ] {
        store
            .append_fact(usage_fact(
                request_key,
                10,
                V3ProviderUsageFactResult::Success,
                Some(&format!("{provider_id}-{}", "x".repeat(256))),
                Vec::new(),
            ))
            .unwrap();
    }
    store.close_generation().unwrap();
    drop(store);

    let encoded_latest_bytes = fs::metadata(&facts_path).unwrap().len();
    let limits = bounded_limits(encoded_latest_bytes - 1, 64, encoded_latest_bytes, 4_096);
    let mut recovered = V3ProviderUsagePersistenceStore::open_with_limits(&path, limits).unwrap();
    recovered
        .append_fact(usage_fact(
            "4444:r-physical-a",
            11,
            V3ProviderUsageFactResult::Success,
            Some(&format!("p-physical-c-{}", "x".repeat(256))),
            Vec::new(),
        ))
        .expect("a non-growing replacement must fit the compacted stable set");
    assert_eq!(
        recovered.facts["request:4444:4444:r-physical-a:"]
            .provider_id
            .as_deref(),
        Some(format!("p-physical-c-{}", "x".repeat(256)).as_str())
    );
    assert_eq!(
        fs::metadata(&facts_path).unwrap().len(),
        encoded_latest_bytes
    );
    assert_eq!(jsonl_line_count(&facts_path), 2);
    assert!(!provider_usage_facts_temp_path(&facts_path).exists());
    recovered.close_generation().unwrap();
    drop(recovered);

    let restarted = V3ProviderUsagePersistenceStore::open_with_limits(&path, limits).unwrap();
    assert_eq!(restarted.facts.len(), 2);
    assert_eq!(
        restarted.facts["request:4444:4444:r-physical-a:"]
            .provider_id
            .as_deref(),
        Some(format!("p-physical-c-{}", "x".repeat(256)).as_str())
    );
    drop(restarted);

    let read = v3_webui_observability_read_provider_usage_with_limits(&path, limits).unwrap();
    assert_eq!(read.facts.len(), 2);
    assert_eq!(
        read.facts
            .iter()
            .find(|fact| fact.request_key == "4444:r-physical-a")
            .and_then(|fact| fact.provider_id.as_deref()),
        Some(format!("p-physical-c-{}", "x".repeat(256)).as_str())
    );
    assert!(read
        .coverage_for(4444)
        .unwrap()
        .gaps
        .iter()
        .any(|gap| gap == "provider_usage_fact_capacity_latest_recovered"));
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn provider_usage_recovery_rejects_unrepresentable_stable_set() {
    let dir = temp_dir("usage-unrepresentable-stable-set");
    let path = dir.join("records.jsonl");
    let facts_path = v3_provider_usage_facts_path(&path);
    let roomy_limits = bounded_limits(65_536, 64, 65_536, 4_096);
    let mut store = V3ProviderUsagePersistenceStore::open_with_limits(&path, roomy_limits).unwrap();
    for (request_key, provider_id) in [
        ("4444:r-unrepresentable-a", "p-unrepresentable-a"),
        ("4444:r-unrepresentable-b", "p-unrepresentable-b"),
    ] {
        store
            .append_fact(usage_fact(
                request_key,
                10,
                V3ProviderUsageFactResult::Success,
                Some(&format!("{provider_id}-{}", "x".repeat(256))),
                Vec::new(),
            ))
            .unwrap();
    }
    store.close_generation().unwrap();
    drop(store);

    let encoded_latest_bytes = fs::metadata(&facts_path).unwrap().len();
    let before_log = fs::read(&facts_path).unwrap();
    let limits = bounded_limits(65_536, 64, encoded_latest_bytes, 4_096);
    let mut recovered = V3ProviderUsagePersistenceStore::open_with_limits(&path, limits).unwrap();
    let before = recovered.facts["request:4444:4444:r-unrepresentable-a:"].clone();
    let error = recovered
        .append_fact(usage_fact(
            "4444:r-unrepresentable-a",
            11,
            V3ProviderUsageFactResult::Success,
            Some(&format!("p-unrepresentable-c-{}", "x".repeat(512))),
            Vec::new(),
        ))
        .unwrap_err();
    assert!(matches!(
        error,
        V3WebuiObservabilityStoreError::ProviderUsageCapacity {
            reason: V3ProviderUsageCapacityReason::PhysicalFactLogBytes,
        }
    ));
    assert_eq!(
        recovered.facts["request:4444:4444:r-unrepresentable-a:"],
        before
    );
    assert_eq!(fs::read(&facts_path).unwrap(), before_log);
    assert!(recovered
        .coverage
        .get(&4444)
        .unwrap()
        .gaps
        .iter()
        .any(|gap| gap == "provider_usage_fact_capacity_physical"));
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn provider_usage_replay_rejects_merged_record_above_complete_fact_cap() {
    let dir = temp_dir("usage-merged-complete-cap");
    let path = dir.join("records.jsonl");
    let facts_path = v3_provider_usage_facts_path(&path);
    let gap_a = "a".repeat(256);
    let gap_b = "b".repeat(256);
    let first = usage_fact(
        "4444:r-merged-complete",
        10,
        V3ProviderUsageFactResult::Unknown,
        None,
        vec![gap_a.as_str()],
    );
    let mut second = usage_fact(
        "4444:r-merged-complete",
        11,
        V3ProviderUsageFactResult::Unknown,
        None,
        vec![gap_b.as_str()],
    );
    let first_line = provider_usage_fact_line(&first).unwrap();
    let second_line = provider_usage_fact_line(&second).unwrap();
    let complete_fact_bytes = first_line.len().max(second_line.len()) as u64;
    let previous = first.clone();
    merge_provider_usage_fact(&previous, &mut second);
    let merged_line = provider_usage_fact_line(&second).unwrap();
    assert!(
        merged_line.len() as u64 > complete_fact_bytes,
        "merged={} first={} second={}",
        merged_line.len(),
        complete_fact_bytes,
        second_line.len()
    );

    let mut journal = first_line;
    journal.push(b'\n');
    journal.extend_from_slice(&second_line);
    journal.push(b'\n');
    fs::write(&facts_path, &journal).unwrap();
    let before = fs::read(&facts_path).unwrap();
    let limits = bounded_limits(65_536, 64, journal.len() as u64, complete_fact_bytes);
    let error = match V3ProviderUsagePersistenceStore::open_with_limits(&path, limits) {
        Ok(_) => panic!("a merged fact over the complete-fact cap must fail store open"),
        Err(error) => error,
    };
    assert!(matches!(
        error,
        V3WebuiObservabilityStoreError::ProviderUsageCapacity {
            reason: V3ProviderUsageCapacityReason::CompleteFactBytes,
        }
    ));
    assert_eq!(fs::read(&facts_path).unwrap(), before);

    let error = match v3_webui_observability_read_provider_usage_with_limits(&path, limits) {
        Ok(_) => panic!("a merged fact over the complete-fact cap must fail public read"),
        Err(error) => error,
    };
    assert!(matches!(
        error,
        V3WebuiObservabilityStoreError::ProviderUsageCapacity {
            reason: V3ProviderUsageCapacityReason::CompleteFactBytes,
        }
    ));
    assert_eq!(fs::read(&facts_path).unwrap(), before);
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn provider_usage_replay_accepts_final_merge_after_bounded_intermediate_exceeds_cap() {
    let dir = temp_dir("usage-merged-complete-cap-recovers");
    let path = dir.join("records.jsonl");
    let facts_path = v3_provider_usage_facts_path(&path);
    let gap_a = "a".repeat(256);
    let gap_b = "b".repeat(256);
    let long_provider = format!("p-long-{}", "x".repeat(512));
    let first = usage_fact(
        "4444:r-merged-recovers",
        10,
        V3ProviderUsageFactResult::Unknown,
        Some(&long_provider),
        vec![gap_a.as_str()],
    );
    let second = usage_fact(
        "4444:r-merged-recovers",
        11,
        V3ProviderUsageFactResult::Unknown,
        None,
        vec![gap_b.as_str()],
    );
    let third = usage_fact(
        "4444:r-merged-recovers",
        12,
        V3ProviderUsageFactResult::Success,
        Some("p-short"),
        Vec::new(),
    );
    let first_line = provider_usage_fact_line(&first).unwrap();
    let second_line = provider_usage_fact_line(&second).unwrap();
    let third_line = provider_usage_fact_line(&third).unwrap();
    let complete_fact_bytes = first_line
        .len()
        .max(second_line.len())
        .max(third_line.len()) as u64;

    let mut intermediate = second.clone();
    merge_provider_usage_fact(&first, &mut intermediate);
    assert!(
        provider_usage_fact_line(&intermediate).unwrap().len() as u64 > complete_fact_bytes,
        "the intermediate merged revision must exceed the record cap"
    );
    let mut final_fact = third.clone();
    merge_provider_usage_fact(&intermediate, &mut final_fact);
    assert!(
        provider_usage_fact_line(&final_fact).unwrap().len() as u64 <= complete_fact_bytes,
        "the final stable revision must fit the record cap"
    );

    let mut journal = first_line;
    journal.push(b'\n');
    journal.extend_from_slice(&second_line);
    journal.push(b'\n');
    journal.extend_from_slice(&third_line);
    journal.push(b'\n');
    fs::write(&facts_path, &journal).unwrap();
    let limits = bounded_limits(65_536, 64, journal.len() as u64, complete_fact_bytes);
    let store = V3ProviderUsagePersistenceStore::open_with_limits(&path, limits).unwrap();
    assert_eq!(store.facts.len(), 1);
    assert_eq!(store.facts.values().next().unwrap(), &final_fact);
    drop(store);

    let store = V3ProviderUsagePersistenceStore::open_with_limits(&path, limits).unwrap();
    assert_eq!(store.facts.values().next().unwrap(), &final_fact);
    drop(store);
    let read = v3_webui_observability_read_provider_usage_with_limits(&path, limits).unwrap();
    assert_eq!(read.facts, vec![final_fact]);
    assert_eq!(fs::read(&facts_path).unwrap(), journal);
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn provider_usage_replay_rejection_preserves_incomplete_tail() {
    let dir = temp_dir("usage-merged-complete-cap-incomplete-tail");
    let path = dir.join("records.jsonl");
    let facts_path = v3_provider_usage_facts_path(&path);
    let gap_a = "a".repeat(256);
    let gap_b = "b".repeat(256);
    let first = usage_fact(
        "4444:r-merged-tail",
        10,
        V3ProviderUsageFactResult::Unknown,
        None,
        vec![gap_a.as_str()],
    );
    let second = usage_fact(
        "4444:r-merged-tail",
        11,
        V3ProviderUsageFactResult::Unknown,
        None,
        vec![gap_b.as_str()],
    );
    let first_line = provider_usage_fact_line(&first).unwrap();
    let second_line = provider_usage_fact_line(&second).unwrap();
    let complete_fact_bytes = first_line.len().max(second_line.len()) as u64;
    let mut merged = second.clone();
    merge_provider_usage_fact(&first, &mut merged);
    assert!(
        provider_usage_fact_line(&merged).unwrap().len() as u64 > complete_fact_bytes,
        "the final stable revision must exceed the record cap"
    );

    let mut journal = first_line;
    journal.push(b'\n');
    journal.extend_from_slice(&second_line);
    journal.push(b'\n');
    journal.extend_from_slice(b"{\"schema\":");
    fs::write(&facts_path, &journal).unwrap();
    let before = fs::read(&facts_path).unwrap();
    let limits = bounded_limits(65_536, 64, journal.len() as u64, complete_fact_bytes);
    let error = match V3ProviderUsagePersistenceStore::open_with_limits(&path, limits) {
        Ok(_) => panic!("a merged fact over the complete-fact cap must fail store open"),
        Err(error) => error,
    };
    assert!(matches!(
        error,
        V3WebuiObservabilityStoreError::ProviderUsageCapacity {
            reason: V3ProviderUsageCapacityReason::CompleteFactBytes,
        }
    ));
    assert_eq!(fs::read(&facts_path).unwrap(), before);
    let error = v3_webui_observability_read_provider_usage_with_limits(&path, limits).unwrap_err();
    assert!(matches!(
        error,
        V3WebuiObservabilityStoreError::ProviderUsageCapacity {
            reason: V3ProviderUsageCapacityReason::CompleteFactBytes,
        }
    ));
    assert_eq!(fs::read(&facts_path).unwrap(), before);
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn provider_usage_bounded_read_and_replace() {
    let dir = temp_dir("usage-bounded-read");
    let path = dir.join("records.jsonl");
    let facts_path = v3_provider_usage_facts_path(&path);
    let limits = bounded_limits(512, 64, 512, 100);
    let mut oversized_record = "x".repeat(200);
    oversized_record.push('\n');
    fs::write(&facts_path, oversized_record).unwrap();
    let error = v3_webui_observability_read_provider_usage_with_limits(&path, limits).unwrap_err();
    assert!(matches!(
        error,
        V3WebuiObservabilityStoreError::ProviderUsageCapacity {
            reason: V3ProviderUsageCapacityReason::CompleteFactBytes,
        }
    ));
    assert_eq!(fs::metadata(&facts_path).unwrap().len(), 201);

    let oversized_log_bytes = limits.physical_fact_log_bytes.checked_add(1).unwrap();
    fs::write(&facts_path, vec![b'x'; oversized_log_bytes as usize]).unwrap();
    let error = v3_webui_observability_read_provider_usage_with_limits(&path, limits).unwrap_err();
    assert!(matches!(
        error,
        V3WebuiObservabilityStoreError::ProviderUsageCapacity {
            reason: V3ProviderUsageCapacityReason::LegacyStoreOverLimit,
        }
    ));
    assert_eq!(
        fs::metadata(&facts_path).unwrap().len(),
        oversized_log_bytes
    );

    let coverage_path = v3_provider_usage_coverage_path(&path);
    fs::write(&coverage_path, "x".repeat(200)).unwrap();
    let _ = v3_webui_observability_read_provider_usage_with_limits(&path, limits).unwrap_err();
    assert_eq!(fs::metadata(&coverage_path).unwrap().len(), 200);

    fs::remove_file(&coverage_path).unwrap();
    fs::remove_file(&facts_path).unwrap();
    let too_many_keys = bounded_limits(8_192, 1, 8_192, 8_192);
    for request_key in ["4444:r-key-a", "4444:r-key-b"] {
        append_provider_usage_fact_line(
            &facts_path,
            &provider_usage_fact_line(&usage_fact(
                request_key,
                10,
                V3ProviderUsageFactResult::Success,
                Some("p1"),
                Vec::new(),
            ))
            .unwrap(),
        )
        .unwrap();
    }
    let error =
        v3_webui_observability_read_provider_usage_with_limits(&path, too_many_keys).unwrap_err();
    assert!(matches!(
        error,
        V3WebuiObservabilityStoreError::ProviderUsageCapacity {
            reason: V3ProviderUsageCapacityReason::FactKeys,
        }
    ));

    fs::write(&facts_path, []).unwrap();
    let first_line = provider_usage_fact_line(&usage_fact(
        "4444:r-latest-a",
        10,
        V3ProviderUsageFactResult::Success,
        Some("p1"),
        Vec::new(),
    ))
    .unwrap();
    append_provider_usage_fact_line(&facts_path, &first_line).unwrap();
    let aggregate_limit = bounded_limits(first_line.len() as u64 + 1, 64, 8_192, 8_192);
    append_provider_usage_fact_line(
        &facts_path,
        &provider_usage_fact_line(&usage_fact(
            "4444:r-latest-b",
            20,
            V3ProviderUsageFactResult::Success,
            Some("p2"),
            Vec::new(),
        ))
        .unwrap(),
    )
    .unwrap();
    append_provider_usage_fact_line(
        &facts_path,
        &provider_usage_fact_line(&V3ProviderUsageFact {
            listener_id: 7777,
            request_key: "7777:r-latest-other".to_string(),
            attempt_ordinal: None,
            request_started_epoch_ms: 30,
            result: V3ProviderUsageFactResult::Success,
            provider_id: Some("p3".to_string()),
            usage: Some(json!({"input_tokens": 30, "output_tokens": 1})),
            gaps: Vec::new(),
        })
        .unwrap(),
    )
    .unwrap();
    let read =
        v3_webui_observability_read_provider_usage_with_limits(&path, aggregate_limit).unwrap();
    assert_eq!(read.facts.len(), 3);
    for listener_id in [4444, 7777] {
        let coverage = read.coverage_for(listener_id).expect("recovered coverage");
        assert!(coverage.detail_incomplete);
        assert!(coverage
            .gaps
            .iter()
            .any(|gap| gap == PROVIDER_USAGE_LATEST_FACT_RECOVERY_GAP));
    }
    let mut store =
        V3ProviderUsagePersistenceStore::open_with_limits(&path, aggregate_limit).unwrap();
    let error = store
        .append_fact(usage_fact(
            "4444:r-latest-c",
            30,
            V3ProviderUsageFactResult::Success,
            Some("p3"),
            Vec::new(),
        ))
        .unwrap_err();
    assert!(matches!(
        error,
        V3WebuiObservabilityStoreError::ProviderUsageCapacity {
            reason: V3ProviderUsageCapacityReason::LatestFactBytes,
        }
    ));
    assert_eq!(jsonl_line_count(&facts_path), 3);
    store.close_generation().unwrap();
    drop(store);
    let persisted =
        v3_webui_observability_read_provider_usage_with_limits(&path, aggregate_limit).unwrap();
    for listener_id in [4444, 7777] {
        assert!(persisted
            .coverage_for(listener_id)
            .unwrap()
            .gaps
            .iter()
            .any(|gap| gap == PROVIDER_USAGE_LATEST_FACT_RECOVERY_GAP));
    }
    let _ = fs::remove_dir_all(dir);
}

#[cfg(unix)]
#[test]
fn unchanged_coverage_does_not_replace_the_file() {
    use std::os::unix::fs::MetadataExt;

    let dir = temp_dir("usage-coverage-stable");
    let path = dir.join("records.jsonl");
    let mut store = V3ProviderUsagePersistenceStore::open(&path).unwrap();
    store.ensure_statistics_coverage(4444, 100).unwrap();
    let coverage_path = v3_provider_usage_coverage_path(&path);
    let inode = fs::metadata(&coverage_path).unwrap().ino();
    store
        .append_fact(usage_fact(
            "4444:r-coverage",
            200,
            V3ProviderUsageFactResult::Success,
            Some("p1"),
            Vec::new(),
        ))
        .unwrap();
    store.flush().unwrap();
    assert_eq!(fs::metadata(&coverage_path).unwrap().ino(), inode);
    store.close_generation().unwrap();
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn usage_fact_ledger_reopens_within_restart_flush_budget() {
    let dir = temp_dir("usage-reopen-restart-budget");
    let path = dir.join("records.jsonl");
    let facts_path = v3_provider_usage_facts_path(&path);
    let mut file = BufWriter::new(fs::File::create(&facts_path).unwrap());
    for index in 0..2048 {
        let fact = usage_fact(
            &format!("4444:restart-{index}"),
            10,
            V3ProviderUsageFactResult::Success,
            Some("p1"),
            Vec::new(),
        );
        file.write_all(&provider_usage_fact_line(&fact).unwrap())
            .unwrap();
        file.write_all(b"\n").unwrap();
    }
    file.flush().unwrap();
    let start = std::time::Instant::now();
    let store = V3ProviderUsagePersistenceStore::open(&path).unwrap();
    let elapsed = start.elapsed();
    std::fs::remove_dir_all(dir).unwrap();
    eprintln!("usage ledger reopen took {elapsed:?}");
    assert_eq!(store.facts.len(), 2048);
    assert!(elapsed < std::time::Duration::from_secs(1));
}

#[test]
fn half_fact_and_detail_tails_are_repaired_with_sticky_gaps() {
    let dir = temp_dir("usage-half-tail");
    let path = dir.join("records.jsonl");
    let fact = usage_fact(
        "4444:r-half",
        10,
        V3ProviderUsageFactResult::Success,
        Some("p1"),
        Vec::new(),
    );
    append_provider_usage_fact_line(
        &v3_provider_usage_facts_path(&path),
        &provider_usage_fact_line(&fact).unwrap(),
    )
    .unwrap();
    v3_webui_observability_append_row(
        &path,
        &json!({
            "request_key": "4444:r-half",
            "event_type": "request.completed",
            "started_epoch_ms": 10,
            "scope": {"port": 4444},
            "result": "success",
            "meta": {"provider_id": "p1"},
            "usage": {"input_tokens": 10, "output_tokens": 1}
        }),
    )
    .unwrap();
    let mut facts = fs::OpenOptions::new()
        .append(true)
        .open(v3_provider_usage_facts_path(&path))
        .unwrap();
    facts.write_all(b"{\"schema_version\":1").unwrap();
    let mut detail = fs::OpenOptions::new().append(true).open(&path).unwrap();
    detail.write_all(b"{\"schema_version\":1").unwrap();

    let mut store = V3ProviderUsagePersistenceStore::open(&path).unwrap();
    store.backfill_detail().unwrap();
    let coverage = v3_webui_observability_read_provider_usage(&path)
        .unwrap()
        .coverage_for(4444)
        .cloned()
        .unwrap();
    assert!(coverage.detail_incomplete);
    assert!(coverage
        .gaps
        .iter()
        .any(|gap| gap == "incomplete_fact_tail"));
    assert!(coverage
        .gaps
        .iter()
        .any(|gap| gap == "incomplete_detail_tail"));

    store
        .append_fact(usage_fact(
            "4444:r-after-tail",
            20,
            V3ProviderUsageFactResult::Success,
            Some("p2"),
            Vec::new(),
        ))
        .unwrap();
    v3_webui_observability_append_row(
        &path,
        &json!({
            "request_key": "4444:r-after-tail",
            "event_type": "request.completed",
            "started_epoch_ms": 20,
            "scope": {"port": 4444},
            "result": "success"
        }),
    )
    .unwrap();
    let read = v3_webui_observability_read_provider_usage(&path).unwrap();
    assert!(read.facts.iter().any(|fact| {
        fact.request_key == "4444:r-after-tail" && fact.result == V3ProviderUsageFactResult::Success
    }));
    assert_eq!(
        v3_webui_observability_read_raw_rows(&path).unwrap().len(),
        2
    );
    store.close_generation().unwrap();
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn half_fact_tail_marks_every_listener_discovered_from_detail() {
    let dir = temp_dir("usage-half-tail-listeners");
    let path = dir.join("records.jsonl");
    for (listener_id, request_key) in [(4444, "4444:r-a"), (7777, "7777:r-b")] {
        v3_webui_observability_append_row(
            &path,
            &json!({
                "request_key": request_key,
                "event_type": "request.completed",
                "started_epoch_ms": 10,
                "scope": {"port": listener_id},
                "result": "success",
                "meta": {"provider_id": "p1"},
                "usage": {"input_tokens": 1, "output_tokens": 1}
            }),
        )
        .unwrap();
    }
    fs::write(
        v3_provider_usage_facts_path(&path),
        b"{\"schema_version\":1",
    )
    .unwrap();

    let mut store = V3ProviderUsagePersistenceStore::open(&path).unwrap();
    store.backfill_detail().unwrap();
    let read = v3_webui_observability_read_provider_usage(&path).unwrap();
    for listener_id in [4444, 7777] {
        let coverage = read.coverage_for(listener_id).expect("listener coverage");
        assert!(coverage.detail_incomplete);
        assert!(coverage
            .gaps
            .iter()
            .any(|gap| gap == "incomplete_fact_tail"));
    }
    store.close_generation().unwrap();
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn provider_usage_close_generation_publishes_closed_state_last() {
    let dir = temp_dir("usage-close-order");
    let path = dir.join("records.jsonl");
    let mut store = V3ProviderUsagePersistenceStore::open(&path).unwrap();
    store.ensure_statistics_coverage(4444, 100).unwrap();
    store
        .append_fact(usage_fact(
            "4444:r-close-order",
            200,
            V3ProviderUsageFactResult::Success,
            Some("p1"),
            Vec::new(),
        ))
        .unwrap();
    assert!(v3_provider_usage_read_generation(&path).unwrap().open);

    let (fenced_tx, fenced_rx) = std::sync::mpsc::channel::<()>();
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    let writer = std::thread::spawn(move || {
        install_coverage_before_close_fence(Box::new(move || {
            fenced_tx.send(()).unwrap();
            release_rx.recv().unwrap();
        }));
        store.close_generation()
    });

    // The writer is parked inside the coverage publication of the closing
    // generation, so the closed state must not be visible yet.
    fenced_rx
        .recv_timeout(std::time::Duration::from_secs(30))
        .expect("close_generation reaches the coverage fence");
    let during_close = v3_provider_usage_read_generation(&path).unwrap();
    let coverage_during_close = v3_webui_observability_read_provider_usage(&path).unwrap();
    release_tx.send(()).unwrap();
    let closed = writer.join().unwrap();

    let final_generation = v3_provider_usage_read_generation(&path).unwrap();
    let final_read = v3_webui_observability_read_provider_usage(&path).unwrap();
    let _ = fs::remove_dir_all(dir);

    assert!(
        during_close.open,
        "a reader must not observe a closed generation before its coverage is durable"
    );
    assert!(
        coverage_during_close.coverage_for(4444).is_some(),
        "the coverage publication of a closing generation is complete at the fence"
    );
    closed.unwrap();
    assert!(!final_generation.open);
    assert!(final_generation.last_normal_end_epoch_ms.is_some());
    let coverage = final_read.coverage_for(4444).expect("listener coverage");
    assert_eq!(coverage.statistics_started_epoch_ms, Some(100));
}

#[test]
fn provider_usage_close_generation_keeps_generation_open_when_coverage_write_fails() {
    let dir = owned_temp_dir("usage-close-coverage-failure");
    let path = dir.join("records.jsonl");
    let mut store = V3ProviderUsagePersistenceStore::open(&path).unwrap();
    store.ensure_statistics_coverage(4444, 100).unwrap();
    let coverage_path = v3_provider_usage_coverage_path(&path);
    assert!(coverage_path.is_file());

    // Occupy the coverage path with a directory so the closing coverage write
    // fails at its own atomic rename instead of being skipped as unchanged.
    fs::remove_file(&coverage_path).unwrap();
    fs::create_dir(&coverage_path).unwrap();

    let error = store.close_generation();
    let on_disk = v3_provider_usage_read_generation(&path).unwrap();

    assert!(
        error.is_err(),
        "the closing coverage write must report its failure"
    );
    assert!(
        store.generation.open,
        "a failed coverage write must leave the in-memory generation open"
    );
    assert!(
        store.generation.last_normal_end_epoch_ms.is_none(),
        "a failed coverage write must not stamp the in-memory normal end"
    );
    assert!(
        on_disk.open,
        "a failed coverage write must not publish the on-disk closed marker"
    );
    assert!(on_disk.last_normal_end_epoch_ms.is_none());

    fs::remove_dir(&coverage_path).unwrap();
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn generation_boundary_distinguishes_abnormal_and_normal_end() {
    let dir = temp_dir("usage-generation");
    let path = dir.join("records.jsonl");
    let mut abandoned = V3ProviderUsagePersistenceStore::open(&path).unwrap();
    abandoned.ensure_statistics_coverage(4444, 10).unwrap();
    drop(abandoned);
    assert!(v3_provider_usage_read_generation(&path).unwrap().open);

    let mut restarted = V3ProviderUsagePersistenceStore::open(&path).unwrap();
    let after_abnormal = v3_webui_observability_read_provider_usage(&path).unwrap();
    assert!(after_abnormal
        .coverage_for(4444)
        .unwrap()
        .gaps
        .iter()
        .any(|gap| gap == "abnormal_previous_generation"));
    restarted.close_generation().unwrap();
    let closed = v3_provider_usage_read_generation(&path).unwrap();
    assert!(!closed.open);
    assert!(closed.last_normal_end_epoch_ms.is_some());
    assert_eq!(closed.abnormal_generation_count, 1);
    drop(restarted);

    let mut reopened = V3ProviderUsagePersistenceStore::open(&path).unwrap();
    let opened_again = v3_provider_usage_read_generation(&path).unwrap();
    assert!(opened_again.open);
    assert_eq!(opened_again.abnormal_generation_count, 1);
    reopened.close_generation().unwrap();
    let _ = std::fs::remove_dir_all(dir);
}
