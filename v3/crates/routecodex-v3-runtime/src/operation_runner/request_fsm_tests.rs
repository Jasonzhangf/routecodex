use super::*;

#[test]
fn terminal_error_actions_bind_the_directive_cleanup_and_final_state() {
    use V3AttemptCleanupReason as Cleanup;
    use V3Error05ExecutionAction as Action;
    use V3RequestErrorStepDirective as Directive;
    use V3RequestFinalizeReason as Reason;
    for (action, qualified, expected) in [
        (
            Action::ProjectTerminal,
            false,
            Directive::TerminalProjectProvider {
                cleanup_reason: Cleanup::TerminalClientError,
                finalize_reason: Reason::UnqualifiedTerminal,
            },
        ),
        (
            Action::RejectNonProviderError,
            true,
            Directive::TerminalRejectNonProvider {
                cleanup_reason: Cleanup::TerminalClientError,
                finalize_reason: Reason::UnqualifiedTerminal,
            },
        ),
        (
            Action::ClientDisconnected,
            true,
            Directive::TerminalClientDisconnect {
                cleanup_reason: Cleanup::Disconnect,
                finalize_reason: Reason::Disconnect,
            },
        ),
    ] {
        let mut driver =
            V3RequestExecutionDriver::start("req", "inv", V3RequestOriginKind::ClientEntry)
                .unwrap();
        let directive = driver.resolve_attempt_error(&action, qualified).unwrap();
        assert_eq!(directive, expected);
        let reason = match expected {
            Directive::TerminalClientDisconnect {
                finalize_reason, ..
            }
            | Directive::TerminalProjectProvider {
                finalize_reason, ..
            }
            | Directive::TerminalRejectNonProvider {
                finalize_reason, ..
            } => finalize_reason,
            Directive::ContinueNextAttempt { .. } => unreachable!(),
        };
        assert_eq!(driver.finalize_receipt().unwrap().reason, reason);
        assert_eq!(
            driver.state(),
            V3RequestExecutionState::Finalized { reason }
        );
        assert_eq!(driver.attempt_cleanups().len(), 1);
        assert_eq!(
            driver.attempt_cleanups()[0].reason,
            attempt_cleanup_reason_for_finalize(reason)
        );
        assert!(driver.resolve_attempt_error(&action, qualified).is_err());
        assert_eq!(driver.attempt_cleanups().len(), 1);
    }
}

#[test]
fn direct_terminal_receipt_propagates_cleanup_failure_and_finalizes_success_once() {
    use crate::kernel_protocol_api::{
        direct_runtime_helpers_stream, finalize_direct_runtime_output,
    };
    let output = || {
        let source = routecodex_v3_error::build_v3_error_01_source_raised(
            V3ErrorSourceKind::InvalidRequest,
            "V3Server03HttpRequestRaw",
            "invalid",
            "invalid",
        );
        direct_runtime_helpers_stream::error_output(
            source,
            vec![],
            &crate::register_responses_direct_hooks(),
        )
    };
    let mut driver =
        V3RequestExecutionDriver::start("req", "inv", V3RequestOriginKind::ClientEntry).unwrap();
    driver.enter_attempt_cycle("attempt").unwrap();
    driver
        .control
        .cleanup_attempt(V3AttemptCleanupReason::Cancel)
        .unwrap();
    let fault = finalize_direct_runtime_output(&mut driver, output());
    assert!(fault
        .diagnostic_source
        .as_ref()
        .unwrap()
        .message
        .contains("attempt cleanup requires an active attempt"));
    assert_eq!(fault.diagnostic_cause.unwrap().code, "invalid");
    assert_eq!(
        fault.terminal_disposition,
        Some(V3ProviderTerminalDisposition::NoResponse)
    );

    let mut driver =
        V3RequestExecutionDriver::start("req2", "inv2", V3RequestOriginKind::ClientEntry).unwrap();
    driver.enter_attempt_cycle("attempt").unwrap();
    driver.mark_buffering().unwrap();
    driver.mark_committing().unwrap();
    let mut success = output();
    success.error_chain = None;
    success.diagnostic_source = None;
    success.client_payload.status = 200;
    success.client_payload.body = crate::nodes::V3ClientBody::Json(serde_json::json!({"ok":true}));
    let success = finalize_direct_runtime_output(&mut driver, success);
    let success = finalize_direct_runtime_output(&mut driver, success);
    assert_eq!(success.client_payload.status, 200);
    assert_eq!(
        driver.finalize_receipt().unwrap().reason,
        V3RequestFinalizeReason::ClientCommit
    );
    assert_eq!(driver.attempt_cleanups().len(), 1);
}

#[test]
fn cannot_commit_without_buffering_or_begin_attempt_before_plan() {
    let ctx = V3RequestExecutionOpContext::default();
    assert!(evaluate_request_execution_transition(
        V3RequestExecutionState::Ingress,
        V3RequestExecutionOp::BeginAttempt,
        &ctx,
    )
    .is_err());
    assert!(evaluate_request_execution_transition(
        V3RequestExecutionState::Attempting { attempt_ordinal: 1 },
        V3RequestExecutionOp::CommitClientResponse,
        &ctx,
    )
    .is_err());
}

#[test]
fn retry_reselect_cleans_up_attempt_before_second_attempt_and_finalizes_once() {
    let mut driver =
        V3RequestExecutionDriver::start("req-1", "inv-1", V3RequestOriginKind::ClientEntry)
            .unwrap();
    driver.mark_planned().unwrap();
    assert_eq!(driver.begin_attempt("attempt-1").unwrap(), 1);
    driver.raise_attempt_error().unwrap();
    let plan = driver
        .apply_error_decision(V3Error05ExecutionAction::Reselect, None)
        .unwrap();
    assert_eq!(
        plan,
        V3RequestExecutionTransitionPlan::RetryOrReselect {
            cleanup_reason: V3AttemptCleanupReason::RetryLaunch,
            next_state: V3RequestExecutionState::Planned,
        }
    );
    assert_eq!(driver.attempt_cleanups().len(), 1);
    assert_eq!(driver.state(), V3RequestExecutionState::Planned);

    assert_eq!(driver.begin_attempt("attempt-2").unwrap(), 2);
    driver.mark_buffering().unwrap();
    driver.mark_committing().unwrap();
    let receipt = driver
        .finalize(V3RequestFinalizeReason::ClientCommit)
        .unwrap();
    assert_eq!(receipt.reason, V3RequestFinalizeReason::ClientCommit);
    assert_eq!(driver.attempt_cleanups().len(), 2);
    assert!(driver.state().is_finalized());

    // Finalized state refuses all further transitions.
    assert!(evaluate_request_execution_transition(
        driver.state(),
        V3RequestExecutionOp::BeginAttempt,
        &V3RequestExecutionOpContext::default(),
    )
    .is_err());
}

#[test]
fn early_finalize_from_active_attempt_cleans_up_attempt_and_request_resources() {
    let mut driver =
        V3RequestExecutionDriver::start("req-2", "inv-2", V3RequestOriginKind::ClientEntry)
            .unwrap();
    driver.mark_planned().unwrap();
    driver.begin_attempt("attempt-1").unwrap();
    let receipt = driver
        .finalize(V3RequestFinalizeReason::Disconnect)
        .unwrap();
    assert_eq!(receipt.reason, V3RequestFinalizeReason::Disconnect);
    assert_eq!(driver.attempt_cleanups().len(), 1);
    assert_eq!(
        driver.attempt_cleanups()[0].reason,
        V3AttemptCleanupReason::Disconnect
    );
}

#[test]
fn drop_finalizes_unsettled_driver_without_panic() {
    let mut driver =
        V3RequestExecutionDriver::start("req-3", "inv-3", V3RequestOriginKind::ClientEntry)
            .unwrap();
    driver.mark_planned().unwrap();
    driver.begin_attempt("attempt-1").unwrap();
    drop(driver);
}

#[test]
fn resolve_attempt_error_unifies_reselect_and_terminal_directives() {
    let mut driver =
        V3RequestExecutionDriver::start("req-4", "inv-4", V3RequestOriginKind::ClientEntry)
            .unwrap();
    driver.enter_attempt_cycle("attempt-2").unwrap();
    let d2 = driver
        .resolve_attempt_error(&V3Error05ExecutionAction::Reselect, false)
        .unwrap();
    assert_eq!(
        d2,
        V3RequestErrorStepDirective::ContinueNextAttempt {
            preserve_retry_selection: true,
            cleanup_reason: V3AttemptCleanupReason::RetryLaunch,
        }
    );

    driver.enter_attempt_cycle("attempt-3").unwrap();
    let d3 = driver
        .resolve_attempt_error(&V3Error05ExecutionAction::ProjectTerminal, true)
        .unwrap();
    assert_eq!(
        d3,
        V3RequestErrorStepDirective::TerminalProjectProvider {
            cleanup_reason: V3AttemptCleanupReason::TerminalClientError,
            finalize_reason: V3RequestFinalizeReason::QualifiedFinalHttpProjection,
        }
    );
    assert!(driver.state().is_finalized());
    assert_eq!(driver.attempt_cleanups().len(), 2);

    let descriptor = request_execution_policy_chain_descriptor();
    assert_eq!(
        descriptor["id"],
        "v3.operation_runner.policy.request_execution"
    );
    assert_eq!(descriptor["chips"].as_array().unwrap().len(), 2);
    assert_eq!(descriptor["execution"].as_array().unwrap().len(), 2);
}
