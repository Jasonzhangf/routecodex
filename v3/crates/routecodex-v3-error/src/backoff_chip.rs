//! Table-driven consecutive error backoff chip (`2s -> 5s -> 9s`).

use routecodex_v3_fsm::{decide_one, DecisionError};

/// Static declarative backoff ladder for consecutive retryable errors.
///
/// Columns: `(min_ordinal, max_ordinal_inclusive, backoff_ms)`.
pub const CONSECUTIVE_ERROR_BACKOFF_TABLE: &[(u32, Option<u32>, u64)] = &[
    (0, Some(0), 0),
    (1, Some(1), 2_000),
    (2, Some(2), 5_000),
    (3, None, 9_000),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn consecutive_error_backoff_table_resolves_2s_5s_9s_ladder() {
        assert_eq!(resolve_consecutive_error_backoff_ms(0).unwrap(), 0);
        assert_eq!(resolve_consecutive_error_backoff_ms(1).unwrap(), 2_000);
        assert_eq!(resolve_consecutive_error_backoff_ms(2).unwrap(), 5_000);
        assert_eq!(resolve_consecutive_error_backoff_ms(3).unwrap(), 9_000);
        assert_eq!(resolve_consecutive_error_backoff_ms(4).unwrap(), 9_000);
        assert_eq!(resolve_consecutive_error_backoff_ms(10).unwrap(), 9_000);
    }
}
