use routecodex_v3_debug::{
    v3_provider_usage_facts_path, v3_webui_observability_append_row,
    v3_webui_observability_read_provider_usage, V3ProviderUsageFactResult,
    V3ProviderUsagePersistenceStore, V3WebuiObservabilityStoreError,
};
use serde_json::json;
use std::alloc::{GlobalAlloc, Layout, System};
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

// Keep this consumer in its own test binary so no other tests share its peak.
struct Meter;
#[global_allocator]
static ALLOCATOR: Meter = Meter;
static LIVE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

// SAFETY: All pointer and layout operations pass through to System unchanged.
unsafe impl GlobalAlloc for Meter {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let ptr = unsafe { System.alloc(layout) };
        if !ptr.is_null() {
            let live = LIVE.fetch_add(layout.size(), Relaxed) + layout.size();
            PEAK.fetch_max(live, Relaxed);
        }
        ptr
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        LIVE.fetch_sub(layout.size(), Relaxed);
        unsafe { System.dealloc(ptr, layout) };
    }
}

struct Fixture(PathBuf);

impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

#[test]
fn backfill_keeps_usage_and_latest_detail_without_retaining_history() {
    let dir = std::env::temp_dir().join(format!("usage-backfill-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let fixture = Fixture(dir);
    let path = fixture.0.join("records.jsonl");
    for i in 0..128 {
        v3_webui_observability_append_row(
            &path,
            &json!({"request_key": format!("4444:other-{i}"), "scope": {"port": 4444},
                "event_type": "request.progress", "started_epoch_ms": 100,
                "detail": "x".repeat(32 * 1024)}),
        )
        .unwrap();
    }
    for (port, event, start, tokens) in [
        (7777, "request.completed", 30, 7),
        (4444, "request.provider_attempt_failed", 10, 0),
        (4444, "request.provider_attempt_failed", 10, 0),
        (4444, "request.completed", 20, 3),
        (4444, "request.completed", 25, 5),
    ] {
        let mut row = json!({"request_key": format!("{port}:r"), "scope": {"port": port},
            "started_epoch_ms": start, "event_type": event, "meta": {"provider_id": "p"}});
        if tokens == 0 {
            row["meta"]["observed_error"] = json!({"attempt_index": 2});
        } else {
            row["result"] = json!("success");
            row["usage"] = json!({"input_tokens": tokens});
        }
        v3_webui_observability_append_row(&path, &row).unwrap();
    }
    v3_webui_observability_append_row(&path, &json!({"scope": {"port": 7777}})).unwrap();
    let mut store = V3ProviderUsagePersistenceStore::open(&path).unwrap();
    let baseline = LIVE.load(Relaxed);
    PEAK.store(baseline, Relaxed);
    store.backfill_detail().unwrap();
    let peak = PEAK.load(Relaxed) - baseline;
    eprintln!("backfill peak above baseline: {peak} bytes");

    let journal = v3_provider_usage_facts_path(&path);
    let original = fs::read(&journal).unwrap();
    store.backfill_detail().unwrap();
    assert_eq!(fs::read(&journal).unwrap(), original);
    let read = v3_webui_observability_read_provider_usage(&path).unwrap();
    let [attempt, first, second] = read.facts.as_slice() else {
        panic!("unexpected facts: {:?}", read.facts);
    };
    assert_eq!(attempt.result, V3ProviderUsageFactResult::FailedAttempt);
    assert_eq!(attempt.attempt_ordinal, Some(2));
    assert_eq!(first.request_started_epoch_ms, 20);
    for (fact, port, tokens, stats, detail) in [(first, 4444, 5, 10, 25), (second, 7777, 7, 30, 30)]
    {
        assert_eq!(fact.listener_id, port);
        assert_eq!(fact.usage, Some(json!({"input_tokens": tokens})));
        let coverage = read.coverage_for(port).unwrap();
        assert_eq!(coverage.statistics_started_epoch_ms, Some(stats));
        assert_eq!(coverage.detail_started_epoch_ms, Some(detail));
        assert_eq!(coverage.gaps, ["incomplete_detail_tail"]);
    }

    for key in ["4444:new", "7777:wrong-port"] {
        v3_webui_observability_append_row(
            &path,
            &json!({"request_key": key, "scope": {"port": 4444}, "event_type": "request.started"}),
        )
        .unwrap();
    }
    assert!(matches!(
        store.backfill_detail(),
        Err(V3WebuiObservabilityStoreError::Decode(_))
    ));
    assert_eq!(fs::read(&journal).unwrap(), original);
    store.close_generation().unwrap();
    // Allow ample room for decoding a single row and the compact key index,
    // but less than one quarter of the unrelated 4 MiB of detail.
    assert!(peak < 1024 * 1024, "backfill retained {peak} bytes");
}
