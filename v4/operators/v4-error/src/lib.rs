// @chip:circuit-pure
//! RouteCodex V4 sealed Error01-06 adjudication domain owner crate.
//!
//! Re-exports `ErrorSettlement` transitions and the
//! `routecodex.v4.error.adjudicate` SESE circuit producing either a
//! next-provider recovery directive or a sealed `SealedError06Terminal`.

pub mod adjudicate_circuit;
pub mod backoff_policy;

pub use adjudicate_circuit::{
    v4_error_adjudicate_circuit, ErrorPlan, ErrorSettlementOutcome, ErrorSourceFacts,
    ErrorSourceKind, SealedError06Terminal, V4ErrorAdjudicateColdPolicy,
    DEFAULT_ERROR_ADJUDICATE_POLICY, ERROR_RECOVERY_PLA,
};
pub use backoff_policy::{
    classify_upstream_error, escalated_cooldown_ms, is_local_overload_retryable,
    resolve_consecutive_error_backoff_ms, resolve_local_overload_backoff_ms,
    resolve_slot_backoff_ms, UpstreamErrorDisposition, UpstreamErrorKind,
    CONCURRENCY_CONFLICT_MARKERS, CONSECUTIVE_ERROR_BACKOFF_TABLE, CONTENT_POLICY_MARKERS,
    IRRECOVERABLE_MARKERS, LOCAL_OVERLOAD_BACKOFF_TABLE, LOCAL_OVERLOAD_RETRYABLE_STATUSES,
    PROVIDER_COOLDOWN_LADDER_MS, SLOT_CONTENTION_BACKOFF_MS, TURN_LIMIT_MARKERS,
    UPSTREAM_ERROR_DISPOSITION_PLA,
};
pub use v4_ontology::states::{
    ErrorSettlementAction, ErrorSettlementEvent, ErrorSettlementState,
    ERROR_SETTLEMENT_TRANSITIONS,
};

#[cfg(test)]
mod tests {
    use super::*;
    use pipeline_runtime::ontology::CompositeChip;
    use pipeline_runtime::operators::flag_lut::{FlagRow, ANY};
    use v4_ontology::sealed::ProviderId;
    use v4_ontology::states::ProviderHealthEvent;

    fn pid(raw: &str) -> ProviderId {
        ProviderId::parse(raw).expect("valid provider id")
    }

    #[test]
    fn http_500_with_next_candidate_recovers_with_cooldown() {
        let facts = ErrorSourceFacts {
            kind: ErrorSourceKind::UpstreamHttp,
            status: Some(500),
            has_remaining_candidate: true,
            provider_id: Some(pid("p-primary")),
        };
        let outcome = v4_error_adjudicate_circuit()
            .run(&DEFAULT_ERROR_ADJUDICATE_POLICY, facts)
            .expect("circuit succeeds");
        assert_eq!(
            outcome,
            ErrorSettlementOutcome::RecoverNextProvider {
                exclude_provider: Some(pid("p-primary")),
                health_event: Some(ProviderHealthEvent::TripCooldown),
                reason_code: "ERR_UPSTREAM_RECOVER",
            }
        );
    }

    #[test]
    fn empty_response_502_recovers_health_neutrally() {
        let facts = ErrorSourceFacts {
            kind: ErrorSourceKind::EmptyResponse502,
            status: Some(502),
            has_remaining_candidate: true,
            provider_id: Some(pid("p-empty")),
        };
        let outcome = v4_error_adjudicate_circuit()
            .run(&DEFAULT_ERROR_ADJUDICATE_POLICY, facts)
            .expect("circuit succeeds");
        assert_eq!(
            outcome,
            ErrorSettlementOutcome::RecoverNextProvider {
                exclude_provider: Some(pid("p-empty")),
                health_event: None,
                reason_code: "ERR_EMPTY_RESPONSE_502",
            }
        );
    }

    #[test]
    fn http_429_without_remaining_candidate_aborts_sealed_without_leaking_429() {
        let facts = ErrorSourceFacts {
            kind: ErrorSourceKind::UpstreamHttp,
            status: Some(429),
            has_remaining_candidate: false,
            provider_id: Some(pid("p-last")),
        };
        let outcome = v4_error_adjudicate_circuit()
            .run(&DEFAULT_ERROR_ADJUDICATE_POLICY, facts)
            .expect("circuit succeeds");
        match outcome {
            ErrorSettlementOutcome::TerminalAbort(term) => {
                assert_eq!(term.status(), 502);
                assert_eq!(term.code(), "ERR_UPSTREAM_EXHAUSTED");
                assert!(!term.message().contains("429"));
            }
            ErrorSettlementOutcome::RecoverNextProvider { .. } => {
                panic!("expected TerminalAbort when exhausted")
            }
        }
    }

    #[test]
    fn request_invalid_aborts_with_400_even_with_remaining_candidate() {
        let facts = ErrorSourceFacts {
            kind: ErrorSourceKind::RequestInvalid,
            status: Some(400),
            has_remaining_candidate: true,
            provider_id: None,
        };
        let outcome = v4_error_adjudicate_circuit()
            .run(&DEFAULT_ERROR_ADJUDICATE_POLICY, facts)
            .expect("circuit succeeds");
        match outcome {
            ErrorSettlementOutcome::TerminalAbort(term) => {
                assert_eq!(term.status(), 400);
                assert_eq!(term.code(), "ERR_REQUEST_INVALID");
            }
            ErrorSettlementOutcome::RecoverNextProvider { .. } => {
                panic!("expected TerminalAbort for invalid request")
            }
        }
    }

    #[test]
    fn transport_error_and_recoverable_4xx_recover_with_cooldown() {
        for status in [None, Some(400), Some(401), Some(403), Some(404), Some(408), Some(422), Some(429)] {
            let kind = if status.is_none() {
                ErrorSourceKind::TransportError
            } else {
                ErrorSourceKind::UpstreamHttp
            };
            let facts = ErrorSourceFacts {
                kind,
                status,
                has_remaining_candidate: true,
                provider_id: Some(pid("p-recover")),
            };
            let outcome = v4_error_adjudicate_circuit()
                .run(&DEFAULT_ERROR_ADJUDICATE_POLICY, facts)
                .expect("circuit succeeds");
            assert!(
                matches!(
                    outcome,
                    ErrorSettlementOutcome::RecoverNextProvider {
                        health_event: Some(ProviderHealthEvent::TripCooldown),
                        reason_code: "ERR_UPSTREAM_RECOVER",
                        ..
                    }
                ),
                "expected recovery for status={status:?}, got {outcome:?}"
            );
        }
    }

    #[test]
    fn http_400_and_422_exhausted_abort_sealed_502() {
        for status in [400, 422] {
            let facts = ErrorSourceFacts {
                kind: ErrorSourceKind::UpstreamHttp,
                status: Some(status),
                has_remaining_candidate: false,
                provider_id: Some(pid("p-last")),
            };
            let outcome = v4_error_adjudicate_circuit()
                .run(&DEFAULT_ERROR_ADJUDICATE_POLICY, facts)
                .expect("circuit succeeds");
            match outcome {
                ErrorSettlementOutcome::TerminalAbort(term) => {
                    assert_eq!(term.status(), 502);
                    assert_eq!(term.code(), "ERR_UPSTREAM_EXHAUSTED");
                    assert!(!term.message().contains(&status.to_string()));
                }
                ErrorSettlementOutcome::RecoverNextProvider { .. } => {
                    panic!("expected TerminalAbort for exhausted status={status}")
                }
            }
        }
    }

    #[test]
    fn exhausted_transport_carries_health_but_http_empty_and_invalid_do_not() {
        for (kind, status, expected) in [
            (ErrorSourceKind::TransportError, None, Some(ProviderHealthEvent::TripCooldown)),
            (ErrorSourceKind::UpstreamHttp, Some(502), None),
            (ErrorSourceKind::EmptyResponse502, Some(502), None),
            (ErrorSourceKind::RequestInvalid, Some(400), None),
        ] {
            let result = v4_error_adjudicate_circuit().run(
                &DEFAULT_ERROR_ADJUDICATE_POLICY,
                ErrorSourceFacts {
                    kind,
                    status,
                    has_remaining_candidate: false,
                    provider_id: Some(pid("p-last")),
                },
            ).expect("settlement");
            match result {
                ErrorSettlementOutcome::TerminalAbort(term) => {
                    assert_eq!(term.provider_id(), Some(pid("p-last")));
                    assert_eq!(term.health_event(), expected);
                }
                other => panic!("expected terminal, got {other:?}"),
            }
        }
    }

    #[test]
    fn uncommon_non_2xx_http_statuses_recover_while_candidates_remain() {
        for status in [307, 402, 405, 409, 410, 413, 415, 451] {
            let recover = v4_error_adjudicate_circuit()
                .run(
                    &DEFAULT_ERROR_ADJUDICATE_POLICY,
                    ErrorSourceFacts {
                        kind: ErrorSourceKind::UpstreamHttp,
                        status: Some(status),
                        has_remaining_candidate: true,
                        provider_id: Some(pid("p-uncommon")),
                    },
                )
                .expect("circuit succeeds");
            assert!(
                matches!(
                    recover,
                    ErrorSettlementOutcome::RecoverNextProvider {
                        health_event: Some(ProviderHealthEvent::TripCooldown),
                        reason_code: "ERR_UPSTREAM_RECOVER",
                        ..
                    }
                ),
                "expected recovery for status={status}, got {recover:?}"
            );
            let exhausted = v4_error_adjudicate_circuit()
                .run(
                    &DEFAULT_ERROR_ADJUDICATE_POLICY,
                    ErrorSourceFacts {
                        kind: ErrorSourceKind::UpstreamHttp,
                        status: Some(status),
                        has_remaining_candidate: false,
                        provider_id: Some(pid("p-uncommon")),
                    },
                )
                .expect("circuit succeeds");
            match exhausted {
                ErrorSettlementOutcome::TerminalAbort(term) => {
                    assert_eq!(term.status(), 502);
                    assert_eq!(term.code(), "ERR_UPSTREAM_EXHAUSTED");
                    assert!(!term.message().contains(&status.to_string()));
                }
                other => panic!("expected TerminalAbort for status={status}, got {other:?}"),
            }
        }
    }

    #[test]
    fn changing_flag_row_changes_settlement_outcome() {
        const ALWAYS_ABORT_PLA: &[FlagRow<ErrorPlan, 4>] = &[FlagRow {
            when: [ANY, ANY, ANY, ANY],
            out: ErrorPlan::AbortExhausted,
        }];
        let policy = V4ErrorAdjudicateColdPolicy {
            pla_rows: ALWAYS_ABORT_PLA,
            settlement_transitions: ERROR_SETTLEMENT_TRANSITIONS,
        };
        let facts = ErrorSourceFacts {
            kind: ErrorSourceKind::UpstreamHttp,
            status: Some(500),
            has_remaining_candidate: true,
            provider_id: Some(pid("p-primary")),
        };
        let outcome = v4_error_adjudicate_circuit()
            .run(&policy, facts)
            .expect("circuit succeeds");
        assert!(matches!(outcome, ErrorSettlementOutcome::TerminalAbort(_)));
    }
}
