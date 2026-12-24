//! Fixed hot-path fixture for the 100x proxy-own-cost ablation target.
//!
//! Run explicitly (excluded from normal test runs):
//! cargo test -p routecodex-v3-runtime --test hotpath_perf_fixture --release \
//!   -- --ignored --nocapture --test-threads=1
//!
//! Each `RCC_HOTPATH_BENCH` line is a JSON sample consumed by
//! `v3/scripts/bench/run-hotpath-bench.mjs`.

use bytes::Bytes;
use routecodex_v3_runtime::{
    build_v3_hub_req_inbound_01_client_raw, build_v3_provider_resp_inbound_01_raw,
    compile_v3_hub_relay_request_hooks, compile_v3_hub_relay_response_hooks,
    V3HubEntryProtocol, V3HubExecutionMode, V3HubInvocationSource, V3HubProviderWireProtocol,
    V3HubRelayResponseHookProfile, V3HubRequestHookProfile, V3HubTransportIntent,
};
use routecodex_v3_sse::{SseFrameSplitter, SseTransportLimits};
use serde_json::{json, Value};
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Instant;

struct CountingAllocator;

static TRACKING: AtomicBool = AtomicBool::new(false);
static ALLOC_COUNT: AtomicU64 = AtomicU64::new(0);
static ALLOC_BYTES: AtomicU64 = AtomicU64::new(0);

unsafe impl GlobalAlloc for CountingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if TRACKING.load(Ordering::Relaxed) {
            ALLOC_COUNT.fetch_add(1, Ordering::Relaxed);
            ALLOC_BYTES.fetch_add(layout.size() as u64, Ordering::Relaxed);
        }
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        if TRACKING.load(Ordering::Relaxed) {
            ALLOC_COUNT.fetch_add(1, Ordering::Relaxed);
            ALLOC_BYTES.fetch_add(new_size as u64, Ordering::Relaxed);
        }
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static GLOBAL: CountingAllocator = CountingAllocator;

fn request_payload(messages: usize, bytes_per_message: usize) -> Vec<u8> {
    let text = "x".repeat(bytes_per_message);
    let input: Vec<Value> = (0..messages)
        .map(|index| {
            json!({
                "role": "user",
                "content": [{
                    "type": "input_text",
                    "text": format!("{index}:{text}")
                }]
            })
        })
        .collect();
    serde_json::to_vec(&json!({
        "model": "bench-model",
        "input": input,
        "stream": false
    }))
    .expect("request fixture serializes")
}

fn response_payload(items: usize, bytes_per_text: usize) -> Vec<u8> {
    let text = "x".repeat(bytes_per_text);
    let output: Vec<Value> = (0..items)
        .map(|index| {
            json!({
                "type": "message",
                "id": format!("msg_{index}"),
                "role": "assistant",
                "status": "completed",
                "content": [{
                    "type": "output_text",
                    "text": format!("{index}:{text}")
                }]
            })
        })
        .collect();
    serde_json::to_vec(&json!({
        "id": "resp_bench",
        "status": "completed",
        "output": output,
        "usage": {"input_tokens": 1, "output_tokens": items}
    }))
    .expect("response fixture serializes")
}

fn sse_payload(frames: usize) -> Bytes {
    let mut payload = String::with_capacity(frames * 96);
    for index in 0..frames {
        payload.push_str("event: response.output_text.delta\n");
        payload.push_str("data: {\"type\":\"response.output_text.delta\",\"delta\":\"");
        payload.push_str(&index.to_string());
        payload.push_str("\"}\n\n");
    }
    Bytes::from(payload)
}

fn measure(name: &str, iterations: usize, mut run: impl FnMut()) -> Value {
    for _ in 0..2 {
        run();
    }
    let mut samples = Vec::with_capacity(iterations);
    let mut alloc_count_total = 0u64;
    let mut alloc_bytes_total = 0u64;
    for _ in 0..iterations {
        ALLOC_COUNT.store(0, Ordering::SeqCst);
        ALLOC_BYTES.store(0, Ordering::SeqCst);
        TRACKING.store(true, Ordering::SeqCst);
        let started = Instant::now();
        run();
        let elapsed = started.elapsed();
        TRACKING.store(false, Ordering::SeqCst);
        samples.push(elapsed.as_nanos());
        alloc_count_total += ALLOC_COUNT.load(Ordering::SeqCst);
        alloc_bytes_total += ALLOC_BYTES.load(Ordering::SeqCst);
    }
    samples.sort_unstable();
    let p50 = samples[samples.len() / 2];
    let p99 = samples[(samples.len().saturating_sub(1) * 99) / 100];
    let total_ns: u128 = samples.iter().sum();
    json!({
        "scenario": name,
        "iterations": iterations,
        "cpu_ns_per_iter": total_ns as f64 / iterations as f64,
        "p50_ns": p50,
        "p99_ns": p99,
        "alloc_count_per_iter": alloc_count_total as f64 / iterations as f64,
        "alloc_bytes_per_iter": alloc_bytes_total as f64 / iterations as f64,
        "alloc_count_total": alloc_count_total,
        "alloc_bytes_total": alloc_bytes_total
    })
}

fn bench_request(name: &str, payload: Vec<u8>, iterations: usize) -> Value {
    let hooks = compile_v3_hub_relay_request_hooks();
    measure(name, iterations, move || {
        let payload: Value = serde_json::from_slice(&payload).expect("request fixture parses");
        let raw = build_v3_hub_req_inbound_01_client_raw(
            payload,
            V3HubEntryProtocol::Responses,
            V3HubInvocationSource::Client,
            V3HubTransportIntent::Json,
        );
        let outcome = hooks
            .run(raw, &V3HubRequestHookProfile::disabled())
            .expect("request hook run");
        std::hint::black_box(outcome.payload());
    })
}

fn bench_response(name: &str, payload: Vec<u8>, iterations: usize) -> Value {
    let hooks = compile_v3_hub_relay_response_hooks();
    measure(name, iterations, move || {
        let payload: Value = serde_json::from_slice(&payload).expect("response fixture parses");
        let raw = build_v3_provider_resp_inbound_01_raw(
            payload,
            V3HubEntryProtocol::Responses,
            V3HubProviderWireProtocol::Responses,
            V3HubExecutionMode::Relay,
            V3HubInvocationSource::Client,
            V3HubTransportIntent::Json,
        );
        let resp02 = hooks.normalize(raw).expect("response normalize");
        let resp03 = hooks
            .govern(resp02, &V3HubRelayResponseHookProfile::empty())
            .expect("response govern");
        std::hint::black_box(resp03.finalized_payload());
    })
}

fn bench_sse(name: &str, payload: Bytes, frames: usize, iterations: usize) -> Value {
    measure(name, iterations, move || {
        let mut splitter = SseFrameSplitter::new(SseTransportLimits::default());
        let parsed = splitter
            .push(payload.clone())
            .expect("fixture SSE frames split");
        assert_eq!(parsed.len(), frames);
        std::hint::black_box(parsed.len());
    })
}

fn emit(result: Value) {
    println!(
        "RCC_HOTPATH_BENCH {}",
        serde_json::to_string(&result).expect("bench result serializes")
    );
}

#[test]
#[ignore = "fixed hot-path fixture; run explicitly with --ignored --nocapture"]
fn hotpath_perf_fixture() {
    emit(bench_request(
        "request_responses_inbound_8kb",
        request_payload(8, 800),
        100,
    ));
    emit(bench_request(
        "request_responses_inbound_128kb",
        request_payload(128, 800),
        30,
    ));
    emit(bench_request(
        "request_responses_inbound_1mb",
        request_payload(1024, 800),
        10,
    ));
    emit(bench_sse(
        "sse_frames_100",
        sse_payload(100),
        100,
        100,
    ));
    emit(bench_sse(
        "sse_frames_1000",
        sse_payload(1000),
        1000,
        20,
    ));
    emit(bench_response(
        "response_responses_json_128kb",
        response_payload(128, 800),
        30,
    ));
}