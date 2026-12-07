use super::*;
use futures_util::StreamExt;
use routecodex_v3_config::{compile_v3_config_05_manifest, parse_v3_config_02_authoring};
use std::sync::{Arc, Mutex};

fn test_limits(
    attempt_max_bytes: usize,
    request_max_bytes: usize,
    process_max_bytes: usize,
) -> V3AttemptStoreLimits {
    V3AttemptStoreLimits {
        attempt_max_bytes,
        attempt_max_frames: 3,
        request_max_bytes,
        process_max_bytes,
        residence_timeout: Duration::from_secs(60),
    }
}

#[test]
fn direct_dsml_complete_rewrite_keeps_budget_and_terminal_reservation() {
    let process = Arc::new(AtomicUsize::new(0));
    let budget = V3AttemptBudget::new_isolated(test_limits(8, 8, 8), process.clone());
    let mut builder = V3CommittedClientSseBuilder::with_budget(budget.clone()).unwrap();
    builder.push(vec![1, 2]).unwrap();
    builder.mark_last_frame_as_terminal().unwrap();
    builder
        .rewrite_complete_attempt::<V3AttemptStoreError>(|_| {
            Ok(Some((vec![vec![3, 4], vec![5, 6]], 1)))
        })
        .unwrap();
    assert_eq!(process.load(Ordering::Acquire), 4);
    assert_eq!(builder.terminal_frame_index, Some(1));
    assert!(matches!(
        builder.rewrite_complete_attempt(|_| Ok::<_, V3AttemptStoreError>(Some((
            vec![vec![0; 9]],
            0
        )))),
        Err(V3AttemptStoreError::LocalResourceExhausted(_))
    ));
    assert_eq!(process.load(Ordering::Acquire), 4);
    builder
        .rewrite_complete_attempt::<V3AttemptStoreError>(|_| Ok(Some((vec![vec![7]], 0))))
        .unwrap();
    assert_eq!(process.load(Ordering::Acquire), 1);
    drop(builder);
    assert_eq!(process.load(Ordering::Acquire), 0);
}

#[test]
fn request_transport_attempt_reservations_are_unbounded_and_byte_limits_remain_effective() {
    let process_bytes = Arc::new(AtomicUsize::new(0));
    let budget = V3AttemptBudget::new_isolated(test_limits(4, 4, 4), Arc::clone(&process_bytes));

    {
        let mut builder = V3CommittedClientSseBuilder::with_budget(budget.clone()).unwrap();
        builder.push(vec![1, 2, 3, 4]).unwrap();
        let error = builder.push(vec![5]).unwrap_err();
        assert!(matches!(
            error,
            V3AttemptStoreError::LocalResourceExhausted(_)
        ));
        assert_eq!(budget.request_resident_bytes(), 4);
        assert_eq!(process_bytes.load(Ordering::Acquire), 4);
    }

    assert_eq!(budget.request_resident_bytes(), 0);
    assert_eq!(process_bytes.load(Ordering::Acquire), 0);
    for expected in 1..=12 {
        assert_eq!(budget.admit_transport_attempt().unwrap(), expected);
    }
    assert_eq!(budget.transport_attempts(), 12);
}

#[test]
fn attempt_budget_consumes_compiled_server_policy() {
    let manifest = compile_v3_config_05_manifest(
        parse_v3_config_02_authoring(
            r#"
version = 3
[pipelines.hub_v1]
skeleton = "hub_v1"
[servers.test]
bind = "127.0.0.1"
port = 4444
routing_group = "default"
[servers.test.execution]
allowed_modes = ["direct", "relay"]
allowed_invocation_sources = ["client", "refill", "dry_run"]
allowed_transports = ["json", "sse"]
attempt_store = { attempt_max_bytes = 11, attempt_max_frames = 12, request_max_bytes = 13, process_max_bytes = 14, residence_timeout_ms = 15 }
[providers.test]
type = "responses"
base_url = "http://127.0.0.1:9/v1"
default_model = "test-model"
auth = { type = "api_key", entries = [{ alias = "key", env = "TEST_KEY" }] }
[providers.test.models.test-model]
capabilities = ["text"]
[route_groups.default.pools.default]
targets = [{ kind = "provider_model", provider = "test", model = "test-model", priority = 1 }]
"#,
        )
        .unwrap(),
    )
    .unwrap();

    let budget = V3AttemptBudget::from_manifest(&manifest, "test").unwrap();
    assert_eq!(budget.inner.limits.attempt_max_bytes, 11);
    assert_eq!(budget.inner.limits.attempt_max_frames, 12);
    assert_eq!(budget.inner.limits.request_max_bytes, 13);
    assert_eq!(budget.inner.limits.process_max_bytes, 14);
    assert_eq!(
        budget.inner.limits.residence_timeout,
        Duration::from_millis(15)
    );
    assert!(matches!(
        V3AttemptBudget::from_manifest(&manifest, "missing"),
        Err(V3AttemptStoreError::InvalidAttemptState(_))
    ));
}

#[test]
fn attempt_store_reserves_before_append_and_releases_on_drop() {
    let process_bytes = Arc::new(AtomicUsize::new(0));
    let budget = V3AttemptBudget::new_isolated(test_limits(4, 4, 4), Arc::clone(&process_bytes));
    let mut builder = V3CommittedClientSseBuilder::with_budget(budget.clone()).unwrap();
    builder.push(vec![1, 2, 3, 4]).unwrap();
    assert_eq!(budget.request_resident_bytes(), 4);
    assert_eq!(process_bytes.load(Ordering::Acquire), 4);
    let error = builder.push(vec![5]).unwrap_err();
    assert!(matches!(
        error,
        V3AttemptStoreError::LocalResourceExhausted(_)
    ));
    assert_eq!(budget.request_resident_bytes(), 4);
    assert_eq!(process_bytes.load(Ordering::Acquire), 4);
    drop(builder);
    assert_eq!(budget.request_resident_bytes(), 0);
    assert_eq!(process_bytes.load(Ordering::Acquire), 0);
}

#[test]
fn attempt_store_process_budget_is_shared_across_requests() {
    let process_bytes = Arc::new(AtomicUsize::new(0));
    let first_budget =
        V3AttemptBudget::new_isolated(test_limits(8, 8, 6), Arc::clone(&process_bytes));
    let second_budget =
        V3AttemptBudget::new_isolated(test_limits(8, 8, 6), Arc::clone(&process_bytes));
    let mut first = V3CommittedClientSseBuilder::with_budget(first_budget).unwrap();
    first.push(vec![1, 2, 3, 4]).unwrap();
    let mut second = V3CommittedClientSseBuilder::with_budget(second_budget).unwrap();
    let error = second.push(vec![5, 6, 7]).unwrap_err();
    assert!(matches!(
        error,
        V3AttemptStoreError::LocalResourceExhausted(_)
    ));
    assert_eq!(process_bytes.load(Ordering::Acquire), 4);
}

#[test]
fn attempt_store_request_budget_is_shared_across_attempts() {
    let process_bytes = Arc::new(AtomicUsize::new(0));
    let budget = V3AttemptBudget::new_isolated(test_limits(8, 6, 16), Arc::clone(&process_bytes));
    let mut first = V3CommittedClientSseBuilder::with_budget(budget.clone()).unwrap();
    first.push(vec![1, 2, 3, 4]).unwrap();
    let mut second = V3CommittedClientSseBuilder::with_budget(budget.clone()).unwrap();
    let error = second.push(vec![5, 6, 7]).unwrap_err();
    assert!(matches!(
        error,
        V3AttemptStoreError::LocalResourceExhausted(_)
    ));
    drop(first);
    second.push(vec![5, 6, 7]).unwrap();
    assert_eq!(budget.request_resident_bytes(), 3);
}

#[test]
fn execution_control_payload_architecture_responses_replay_reuses_request_reservation() {
    let process_bytes = Arc::new(AtomicUsize::new(0));
    let mut limits = test_limits(8_192, 4_096, 16_384);
    limits.attempt_max_frames = 16;
    let budget = V3AttemptBudget::new_isolated(limits, Arc::clone(&process_bytes));
    let mut provider_attempt = V3CommittedClientSseBuilder::with_budget(budget.clone()).unwrap();
    provider_attempt.push(vec![0; 4_095]).unwrap();

    let error = match crate::hub_v1::build_v3_server_resp_outbound_06_sse_transport_frames_from_resp05_with_budget(
        serde_json::json!({"id": "resp-shared-budget", "status": "completed", "output": []}),
        budget.clone(),
    ) {
        Ok(_) => panic!("client replay must not escape the active request reservation"),
        Err(error) => error,
    };
    assert!(error.contains("request provider SSE resident byte limit"));
    assert_eq!(budget.request_resident_bytes(), 4_095);

    drop(provider_attempt);
    let replay = crate::hub_v1::build_v3_server_resp_outbound_06_sse_transport_frames_from_resp05_with_budget(
        serde_json::json!({"id": "resp-shared-budget", "status": "completed", "output": []}),
        budget.clone(),
    )
    .expect("released provider reservation must admit the same request replay");
    drop(replay);
    assert_eq!(budget.request_resident_bytes(), 0);
    assert_eq!(process_bytes.load(Ordering::Acquire), 0);
}

#[test]
fn execution_control_payload_architecture_anthropic_replay_reuses_request_reservation() {
    let process_bytes = Arc::new(AtomicUsize::new(0));
    let budget = V3AttemptBudget::new_isolated(
        test_limits(8_192, 4_096, 16_384),
        Arc::clone(&process_bytes),
    );
    let mut provider_attempt = V3CommittedClientSseBuilder::with_budget(budget.clone()).unwrap();
    provider_attempt.push(vec![0; 4_095]).unwrap();
    let response = serde_json::json!({
        "events": [{
            "event": "message_stop",
            "data": {"type": "message_stop"}
        }]
    });

    let error = match crate::hub_v1::project_v3_anthropic_client_sse_stream_with_budget(
        response.clone(),
        budget.clone(),
    ) {
        Ok(_) => panic!("client replay must not escape the active request reservation"),
        Err(error) => error,
    };
    assert!(error
        .to_string()
        .contains("request provider SSE resident byte limit"));
    assert_eq!(budget.request_resident_bytes(), 4_095);

    drop(provider_attempt);
    let (_, replay) =
        crate::hub_v1::project_v3_anthropic_client_sse_stream_with_budget(response, budget.clone())
            .expect("released provider reservation must admit the same request replay");
    drop(replay);
    assert_eq!(budget.request_resident_bytes(), 0);
    assert_eq!(process_bytes.load(Ordering::Acquire), 0);
}

#[test]
fn expired_residence_keeps_transport_attempt_accounting_available() {
    let process_bytes = Arc::new(AtomicUsize::new(0));
    let mut limits = test_limits(8, 8, 8);
    limits.residence_timeout = Duration::ZERO;
    let budget = V3AttemptBudget::new_isolated(limits, Arc::clone(&process_bytes));
    assert_eq!(budget.admit_transport_attempt().unwrap(), 1);
    assert_eq!(budget.admit_transport_attempt().unwrap(), 2);
    assert_eq!(process_bytes.load(Ordering::Acquire), 0);
}

#[test]
fn sealed_replay_holds_reservation_until_stream_drop() {
    let process_bytes = Arc::new(AtomicUsize::new(0));
    let budget = V3AttemptBudget::new_isolated(test_limits(8, 8, 8), Arc::clone(&process_bytes));
    let mut builder = V3CommittedClientSseBuilder::with_budget(budget.clone()).unwrap();
    builder.push(vec![1, 2, 3]).unwrap();
    builder.mark_last_frame_as_terminal().unwrap();
    let stream = builder.seal_after_validated_terminal().unwrap();
    assert_eq!(budget.request_resident_bytes(), 3);
    drop(stream);
    assert_eq!(budget.request_resident_bytes(), 0);
    assert_eq!(process_bytes.load(Ordering::Acquire), 0);
}

async fn observed_terminal_after_drop(frames_to_consume: usize) -> V3CommittedSseTerminal {
    let mut builder = V3CommittedClientSseBuilder::new();
    builder
        .push(b"event: response.created\n\n".to_vec())
        .unwrap();
    builder
        .push(b"event: response.completed\n\n".to_vec())
        .unwrap();
    builder.mark_last_frame_as_terminal().unwrap();
    builder.push(b"event: ping\n\n".to_vec()).unwrap();
    let terminal = Arc::new(Mutex::new(None));
    let observed_terminal = Arc::clone(&terminal);
    let mut stream = builder.seal_after_validated_terminal().unwrap().observe(
        |_| {},
        move |value| {
            *observed_terminal.lock().unwrap() = Some(value);
        },
    );
    for _ in 0..frames_to_consume {
        stream.next().await.expect("sealed replay frame");
    }
    drop(stream);
    let terminal = terminal
        .lock()
        .unwrap()
        .expect("drop must finalize the committed handoff");
    terminal
}

#[tokio::test]
async fn committed_sse_terminal_callback_waits_until_terminal_frame_is_returned() {
    let mut builder = V3CommittedClientSseBuilder::new();
    builder
        .push(b"event: response.completed\n\n".to_vec())
        .unwrap();
    builder.mark_last_frame_as_terminal().unwrap();
    let terminal = Arc::new(Mutex::new(None));
    let observed_terminal = Arc::clone(&terminal);
    let terminal_writer = Arc::clone(&terminal);
    let mut stream = builder.seal_after_validated_terminal().unwrap().observe(
        move |_| {
            assert!(
                observed_terminal.lock().unwrap().is_none(),
                "terminal callback must not run during frame callback"
            );
        },
        move |value| {
            *terminal_writer.lock().unwrap() = Some(value);
        },
    );

    assert!(stream.next().await.is_some());
    assert!(terminal.lock().unwrap().is_none());
    assert!(stream.next().await.is_none());
    assert_eq!(
        terminal.lock().unwrap().as_ref(),
        Some(&V3CommittedSseTerminal::Completed)
    );
}

#[tokio::test]
async fn committed_sse_drop_before_last_handoff_frame_remains_dropped() {
    assert_eq!(
        observed_terminal_after_drop(1).await,
        V3CommittedSseTerminal::Dropped
    );
}

#[tokio::test]
async fn committed_sse_drop_after_last_handoff_frame_is_completed() {
    assert_eq!(
        observed_terminal_after_drop(2).await,
        V3CommittedSseTerminal::Completed
    );
}

/// Assert that a seal rejection is the typed `InvalidAttemptState` naming the
/// given cause. Keeping the cause check explicit stops a future refactor from
/// swapping the rejection reason for an unrelated failure that happens to be
/// typed the same way.
fn assert_attempt_state_cause(error: V3AttemptStoreError, cause: &str) {
    match error {
        V3AttemptStoreError::InvalidAttemptState(message) => assert!(
            message.contains(cause),
            "seal rejection must name its own cause {cause:?}, got {message:?}"
        ),
        other => panic!("expected InvalidAttemptState naming {cause:?}, got {other:?}"),
    }
}

/// Negative contract: a builder that never received a frame must not seal,
/// because an empty provider stream is not a committed client stream. The
/// failure is typed and stays local, so the caller can classify it instead of
/// projecting a silent empty success to the client.
#[test]
fn seal_without_any_frame_is_rejected_and_yields_no_committed_stream() {
    let builder = V3CommittedClientSseBuilder::new();
    match builder.seal_after_validated_terminal() {
        Err(error) => assert_attempt_state_cause(error, "empty stream"),
        Ok(_) => panic!("an empty attempt must never seal into a committed client stream"),
    }
}

/// Negative contract: frames without a validated terminal must not seal. A
/// provider attempt whose codec never identified the terminal frame cannot be
/// committed, otherwise the client would receive a truncated success.
#[test]
fn seal_with_frames_but_without_terminal_mark_is_rejected() {
    let mut builder = V3CommittedClientSseBuilder::new();
    builder.push(b"data: first-delta\n\n".to_vec()).unwrap();
    match builder.seal_after_validated_terminal() {
        Err(error) => assert_attempt_state_cause(error, "terminal frame"),
        Ok(_) => panic!("an attempt without a validated terminal must never seal"),
    }
}

/// Contract witness: marking a terminal twice keeps the first validated
/// terminal index instead of silently moving the commitment point. The seal
/// therefore succeeds, but the retained terminal is still frame 0 — the only
/// frame the codec ever validated as terminal.
#[test]
fn repeated_terminal_mark_keeps_the_first_validated_terminal_index() {
    let mut builder = V3CommittedClientSseBuilder::new();
    builder.push(b"data: first\n\n".to_vec()).unwrap();
    builder.mark_last_frame_as_terminal().unwrap();
    builder.push(b"data: second\n\n".to_vec()).unwrap();
    builder.mark_last_frame_as_terminal().unwrap();
    assert_eq!(
        builder.last_marked_terminal_frame_index(),
        Some(0),
        "a later mark must not move an already validated terminal"
    );
    let stream = builder
        .seal_after_validated_terminal()
        .expect("a validated terminal remains sealable");
    assert_eq!(stream.terminal_frame_index, 0);
}

/// Negative contract: an attempt whose terminal frame never fits the byte
/// budget can never gain a validated terminal, so sealing is rejected and no
/// committed client stream exists.
///
/// This is the builder half of the production relay collector contract
/// (`hub_v1/skeleton/relay_runtime_core.rs`): the collection loop stops on the
/// first rejected `push` without marking that frame terminal, and the caller
/// turns the local store failure into a terminal error instead of framing a
/// stream. Nothing may be sealed once the attempt could not carry its terminal.
#[test]
fn seal_after_exhausted_attempt_budget_yields_no_committed_stream() {
    let process_bytes = Arc::new(AtomicUsize::new(0));
    let budget = V3AttemptBudget::new_isolated(test_limits(4, 4, 4), Arc::clone(&process_bytes));
    let mut builder = V3CommittedClientSseBuilder::with_budget(budget.clone()).unwrap();
    builder.push(b"data".to_vec()).unwrap();
    let rejection = builder.push(b"terminal\n\n".to_vec()).unwrap_err();
    assert!(
        matches!(rejection, V3AttemptStoreError::LocalResourceExhausted(_)),
        "the terminal frame must be rejected by the attempt byte budget, got {rejection:?}"
    );
    match builder.seal_after_validated_terminal() {
        Ok(_) => panic!("an over-budget attempt must never seal into a committed client stream"),
        Err(error) => {
            assert_attempt_state_cause(error, "did not identify the committed terminal frame");
            assert_eq!(budget.request_resident_bytes(), 0);
            assert_eq!(process_bytes.load(Ordering::Acquire), 0);
        }
    }
}
