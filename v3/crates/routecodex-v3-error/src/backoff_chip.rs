//! Table-driven consecutive error backoff chips.

use routecodex_v3_fsm::{decide_one, DecisionError};

/// Static declarative backoff ladder for consecutive retryable errors.
///
/// Columns: `(min_ordinal, max_ordinal_inclusive, backoff_ms)`.
// @table:decisions object=ConsecutiveErrorBackoff module=error-backoff
pub const CONSECUTIVE_ERROR_BACKOFF_TABLE: &[(u32, Option<u32>, u64)] = &[
    (0, Some(0), 0),
    (1, Some(1), 2_000),
    (2, Some(2), 5_000),
    (3, None, 9_000),
];

/// Static declarative overload backoff ladder for `local = true` providers
/// configured with `wait_until_slot = true` (`15s -> 35s -> 69s`).
///
/// Columns: `(min_ordinal, max_ordinal_inclusive, backoff_ms)`.
// @table:decisions object=LocalOverloadBackoff module=error-backoff
pub const LOCAL_OVERLOAD_BACKOFF_TABLE: &[(u32, Option<u32>, u64)] = &[
    (0, Some(0), 0),
    (1, Some(1), 15_000),
    (2, Some(2), 35_000),
    (3, None, 69_000),
];

/// Pure zero-IO chip resolving the backoff duration in milliseconds for the
/// given 1-based consecutive error ordinal via `routecodex_v3_fsm::decide_one`.
pub fn resolve_consecutive_error_backoff_ms(
    consecutive_error_ordinal: u32,
) -> Result<u64, DecisionError> {
    decide_one(
        CONSECUTIVE_ERROR_BACKOFF_TABLE,
        |&(min_ord, max_ord, _)| {
            consecutive_error_ordinal >= min_ord
                && max_ord.is_none_or(|max| consecutive_error_ordinal <= max)
        },
        |&(_, _, backoff_ms)| backoff_ms,
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct V3ConsecutiveBackoffFacts {
    pub attempt_dispatched: bool,
    pub same_provider: bool,
    pub has_budget_for_backoff: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3ConsecutiveBackoffDecision {
    SkipPreDispatch,
    SkipDifferentProvider,
    SkipNearResidenceDeadline,
    ApplyLadder,
}

/// Static declarative eligibility table controlling whether a retryable failure
/// consumes and sleeps the consecutive error backoff ladder.
///
/// Columns: `(attempt_dispatched, same_provider_opt, has_budget_for_backoff_opt, decision)`.
// @table:decisions object=ConsecutiveErrorBackoffEligibility module=error-backoff
pub const CONSECUTIVE_ERROR_BACKOFF_ELIGIBILITY_TABLE: &[(
    bool,
    Option<bool>,
    Option<bool>,
    V3ConsecutiveBackoffDecision,
)] = &[
    (
        false,
        None,
        None,
        V3ConsecutiveBackoffDecision::SkipPreDispatch,
    ),
    (
        true,
        Some(false),
        None,
        V3ConsecutiveBackoffDecision::SkipDifferentProvider,
    ),
    (
        true,
        Some(true),
        Some(false),
        V3ConsecutiveBackoffDecision::SkipNearResidenceDeadline,
    ),
    (
        true,
        Some(true),
        Some(true),
        V3ConsecutiveBackoffDecision::ApplyLadder,
    ),
];

/// Pure zero-IO chip resolving whether a failure should skip backoff before
/// dispatch, skip backoff when failing over to a different provider, skip
/// backoff near the residence deadline, or apply the ladder via
/// `routecodex_v3_fsm::decide_one`.
pub fn resolve_consecutive_error_backoff_decision(
    facts: &V3ConsecutiveBackoffFacts,
) -> Result<V3ConsecutiveBackoffDecision, DecisionError> {
    decide_one(
        CONSECUTIVE_ERROR_BACKOFF_ELIGIBILITY_TABLE,
        |&(dispatched, same_provider, budget, _)| {
            dispatched == facts.attempt_dispatched
                && same_provider.is_none_or(|expected| expected == facts.same_provider)
                && budget.is_none_or(|expected| expected == facts.has_budget_for_backoff)
        },
        |&(_, _, _, decision)| decision,
    )
}

/// Pure zero-IO chip resolving the overload backoff duration in milliseconds
/// for a declared `local = true` provider. Uses `custom_ladder` (1-based index,
/// clamped to the last element) when provided and non-empty, otherwise evaluates
/// `LOCAL_OVERLOAD_BACKOFF_TABLE` via `routecodex_v3_fsm::decide_one`.
pub fn resolve_local_overload_backoff_ms(
    consecutive_error_ordinal: u32,
    custom_ladder: Option<&[u64]>,
) -> Result<u64, DecisionError> {
    if consecutive_error_ordinal == 0 {
        return Ok(0);
    }
    if let Some(ladder) = custom_ladder.filter(|l| !l.is_empty()) {
        let idx = usize::try_from(consecutive_error_ordinal.saturating_sub(1))
            .unwrap_or(usize::MAX)
            .min(ladder.len() - 1);
        return Ok(ladder[idx]);
    }
    decide_one(
        LOCAL_OVERLOAD_BACKOFF_TABLE,
        |&(min_ord, max_ord, _)| {
            consecutive_error_ordinal >= min_ord
                && max_ord.is_none_or(|max| consecutive_error_ordinal <= max)
        },
        |&(_, _, backoff_ms)| backoff_ms,
    )
}

/// Static declarative table classifying whether a failure status on a
/// `local = true && wait_until_slot = true` provider should enter escalating
/// local overload backoff and retry instead of terminating the client request.
///
/// Columns: `(matches_status, retryable)`.
/// `None` covers transport, timeout, connection error, and empty stream failures.
pub const LOCAL_OVERLOAD_RETRYABLE_STATUS_TABLE: &[(Option<u16>, bool)] = &[
    (None, true),
    (Some(408), true),
    (Some(429), true),
    (Some(500), true),
    (Some(502), true),
    (Some(503), true),
    (Some(504), true),
    (Some(599), true),
];

/// Pure zero-IO chip returning whether `status` is retryable for local overload
/// backoff via `routecodex_v3_fsm::decide_one`.
pub fn is_retryable_local_overload_status(status: Option<u16>) -> bool {
    decide_one(
        LOCAL_OVERLOAD_RETRYABLE_STATUS_TABLE,
        |&(entry_status, _)| entry_status == status,
        |&(_, retryable)| retryable,
    )
    .unwrap_or(false)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct V3LocalOverloadRetryFacts {
    pub is_local: bool,
    pub wait_until_slot: bool,
    pub is_terminal_exhaustion: bool,
    pub is_retryable_source: bool,
    pub status: Option<u16>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3LocalOverloadRetryDecision {
    RetryWithBackoff,
    PreserveTerminal,
}

/// One declarative row: `(retry_eligible, decision)`.
pub type V3LocalOverloadRetryRuleRow = (bool, V3LocalOverloadRetryDecision);

// @table:decisions object=LocalOverloadRetryDecision module=error-backoff
pub const LOCAL_OVERLOAD_RETRY_DECISION_TABLE: &[V3LocalOverloadRetryRuleRow] = &[
    (true, V3LocalOverloadRetryDecision::RetryWithBackoff),
    (false, V3LocalOverloadRetryDecision::PreserveTerminal),
];

/// Pure zero-IO chip resolving whether a terminal failure on a provider should
/// enter escalating local overload backoff and retry or preserve the terminal
/// outcome, via `routecodex_v3_fsm::decide_one`.
pub fn resolve_local_overload_retry(
    facts: &V3LocalOverloadRetryFacts,
) -> Result<V3LocalOverloadRetryDecision, DecisionError> {
    let retry_eligible = facts.is_local
        && facts.wait_until_slot
        && facts.is_terminal_exhaustion
        && facts.is_retryable_source
        && is_retryable_local_overload_status(facts.status);
    decide_one(
        LOCAL_OVERLOAD_RETRY_DECISION_TABLE,
        |&(matches, _)| matches == retry_eligible,
        |&(_, decision)| decision,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn consecutive_error_backoff_eligibility_table_covers_all_combinations() {
        assert_eq!(
            resolve_consecutive_error_backoff_decision(&V3ConsecutiveBackoffFacts {
                attempt_dispatched: false,
                same_provider: false,
                has_budget_for_backoff: false,
            })
            .unwrap(),
            V3ConsecutiveBackoffDecision::SkipPreDispatch
        );
        assert_eq!(
            resolve_consecutive_error_backoff_decision(&V3ConsecutiveBackoffFacts {
                attempt_dispatched: false,
                same_provider: true,
                has_budget_for_backoff: true,
            })
            .unwrap(),
            V3ConsecutiveBackoffDecision::SkipPreDispatch
        );
        assert_eq!(
            resolve_consecutive_error_backoff_decision(&V3ConsecutiveBackoffFacts {
                attempt_dispatched: true,
                same_provider: false,
                has_budget_for_backoff: true,
            })
            .unwrap(),
            V3ConsecutiveBackoffDecision::SkipDifferentProvider
        );
        assert_eq!(
            resolve_consecutive_error_backoff_decision(&V3ConsecutiveBackoffFacts {
                attempt_dispatched: true,
                same_provider: false,
                has_budget_for_backoff: false,
            })
            .unwrap(),
            V3ConsecutiveBackoffDecision::SkipDifferentProvider
        );
        assert_eq!(
            resolve_consecutive_error_backoff_decision(&V3ConsecutiveBackoffFacts {
                attempt_dispatched: true,
                same_provider: true,
                has_budget_for_backoff: false,
            })
            .unwrap(),
            V3ConsecutiveBackoffDecision::SkipNearResidenceDeadline
        );
        assert_eq!(
            resolve_consecutive_error_backoff_decision(&V3ConsecutiveBackoffFacts {
                attempt_dispatched: true,
                same_provider: true,
                has_budget_for_backoff: true,
            })
            .unwrap(),
            V3ConsecutiveBackoffDecision::ApplyLadder
        );
    }

    #[test]
    fn consecutive_error_backoff_table_resolves_2s_5s_9s_ladder() {
        assert_eq!(resolve_consecutive_error_backoff_ms(0).unwrap(), 0);
        assert_eq!(resolve_consecutive_error_backoff_ms(1).unwrap(), 2_000);
        assert_eq!(resolve_consecutive_error_backoff_ms(2).unwrap(), 5_000);
        assert_eq!(resolve_consecutive_error_backoff_ms(3).unwrap(), 9_000);
        assert_eq!(resolve_consecutive_error_backoff_ms(4).unwrap(), 9_000);
        assert_eq!(resolve_consecutive_error_backoff_ms(10).unwrap(), 9_000);
    }

    #[test]
    fn local_overload_backoff_table_resolves_default_15s_35s_69s_ladder() {
        assert_eq!(resolve_local_overload_backoff_ms(0, None).unwrap(), 0);
        assert_eq!(resolve_local_overload_backoff_ms(1, None).unwrap(), 15_000);
        assert_eq!(resolve_local_overload_backoff_ms(2, None).unwrap(), 35_000);
        assert_eq!(resolve_local_overload_backoff_ms(3, None).unwrap(), 69_000);
        assert_eq!(resolve_local_overload_backoff_ms(4, None).unwrap(), 69_000);
        assert_eq!(resolve_local_overload_backoff_ms(10, None).unwrap(), 69_000);
    }

    #[test]
    fn local_overload_backoff_resolves_custom_ladder_and_clamps() {
        let ladder = [50, 100, 150];
        assert_eq!(
            resolve_local_overload_backoff_ms(0, Some(&ladder)).unwrap(),
            0
        );
        assert_eq!(
            resolve_local_overload_backoff_ms(1, Some(&ladder)).unwrap(),
            50
        );
        assert_eq!(
            resolve_local_overload_backoff_ms(2, Some(&ladder)).unwrap(),
            100
        );
        assert_eq!(
            resolve_local_overload_backoff_ms(3, Some(&ladder)).unwrap(),
            150
        );
        assert_eq!(
            resolve_local_overload_backoff_ms(9, Some(&ladder)).unwrap(),
            150
        );
    }

    #[test]
    fn local_overload_retryable_status_table_classifies_statuses() {
        for status in [
            None,
            Some(408),
            Some(429),
            Some(500),
            Some(502),
            Some(503),
            Some(504),
            Some(599),
        ] {
            assert!(
                is_retryable_local_overload_status(status),
                "expected retryable for {status:?}"
            );
        }
        for status in [400, 401, 402, 403, 404, 413, 422] {
            assert!(
                !is_retryable_local_overload_status(Some(status)),
                "expected non-retryable for {status}"
            );
        }
    }

    #[test]
    fn local_overload_retry_decision_table_covers_retry_and_preserve_branches() {
        let base = V3LocalOverloadRetryFacts {
            is_local: true,
            wait_until_slot: true,
            is_terminal_exhaustion: true,
            is_retryable_source: true,
            status: Some(429),
        };
        assert_eq!(
            resolve_local_overload_retry(&base).unwrap(),
            V3LocalOverloadRetryDecision::RetryWithBackoff
        );
        assert_eq!(
            resolve_local_overload_retry(&V3LocalOverloadRetryFacts {
                status: None,
                ..base
            })
            .unwrap(),
            V3LocalOverloadRetryDecision::RetryWithBackoff
        );
        for non_retry in [
            V3LocalOverloadRetryFacts {
                is_local: false,
                ..base
            },
            V3LocalOverloadRetryFacts {
                wait_until_slot: false,
                ..base
            },
            V3LocalOverloadRetryFacts {
                is_terminal_exhaustion: false,
                ..base
            },
            V3LocalOverloadRetryFacts {
                is_retryable_source: false,
                ..base
            },
            V3LocalOverloadRetryFacts {
                status: Some(400),
                ..base
            },
        ] {
            assert_eq!(
                resolve_local_overload_retry(&non_retry).unwrap(),
                V3LocalOverloadRetryDecision::PreserveTerminal,
                "expected PreserveTerminal for {non_retry:?}"
            );
        }
    }
}
