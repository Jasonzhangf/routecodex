//! Consolidated public-entry server contract suite.
//!
//! Combines 14 single-issue public HTTP contract suites that all synchronize
//! process-local `HOME` fixture isolation through `support/fa22072_test_home.rs`
//! into a single linked integration test binary, eliminating 13 redundant
//! ~150 MB binary link steps while keeping each source file at its canonical path.

#[path = "e041a3b_response_timeout.rs"]
mod e041a3b_response_timeout;
#[path = "e37891a_admission_nonblocking.rs"]
mod e37891a_admission_nonblocking;
#[path = "e37891a_jenny_sse.rs"]
mod e37891a_jenny_sse;
#[path = "fa22072_error_decoupling.rs"]
mod fa22072_error_decoupling;
#[path = "fa22072_exec_probe_rollback.rs"]
mod fa22072_exec_probe_rollback;
#[path = "fa22072_probe_fairness.rs"]
mod fa22072_probe_fairness;
#[path = "issue23fe689_provider_terminal_ledger_row.rs"]
mod issue23fe689_provider_terminal_ledger_row;
#[path = "issue7517a07_terminal_ledger_status.rs"]
mod issue7517a07_terminal_ledger_status;
#[path = "issue885bb74_responses_failed_attempt_evidence.rs"]
mod issue885bb74_responses_failed_attempt_evidence;
#[path = "issue955d28d_next_candidate_public.rs"]
mod issue955d28d_next_candidate_public;
#[path = "issue9b6133c_late_tool_call_id_public.rs"]
mod issue9b6133c_late_tool_call_id_public;
#[path = "no_first_failure_cooldown_blackbox.rs"]
mod no_first_failure_cooldown_blackbox;
#[path = "refill_timing_public.rs"]
mod refill_timing_public;
#[path = "strict_attempt_buffer_public.rs"]
mod strict_attempt_buffer_public;

// Two distinct `#[path]` copies mirror the per-module copies inside the 14
// included suites: their lock instances must still refer to one process-wide lease.
#[allow(dead_code)]
#[path = "support/fa22072_test_home.rs"]
mod process_lease_copy_a;
#[allow(dead_code)]
#[path = "support/fa22072_test_home.rs"]
mod process_lease_copy_b;

#[tokio::test]
// The lease token is deliberately inert, so releasing the binding is the point of the probe.
#[allow(clippy::drop_non_drop)]
async fn process_home_lease_is_shared_across_module_copies() {
    let first_owner = process_lease_copy_a::ServerTestLock::new();
    let second_owner = process_lease_copy_b::ServerTestLock::new();
    let (guard, token) = first_owner.lock().await;
    assert!(
        second_owner.lease_is_held(),
        "a module-copy lease must observe the process-wide HOME lease owner"
    );
    drop(token);
    assert!(
        second_owner.lease_is_held(),
        "dropping the binding token must not release the process-wide HOME lease"
    );
    drop(guard);
}
