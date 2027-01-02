// @chip:circuit-pure
//! Pure table-driven V3-aligned error disposition, cooldown escalation,
//! consecutive-error backoff, and local-overload retry policies.

use pipeline_runtime::operators::flag_lut::{FlagRow, Tagged, ANY, IS, NOT};
use pipeline_runtime::operators::{cmp, logic, lut, mux};
use v4_ontology::l0::{l0_decide_flag_pla, V4L0FlagPlaPolicy};

/// Default cooldown escalation ladder (ms) across consecutive provider failures.
pub const PROVIDER_COOLDOWN_LADDER_MS: &[u64] = &[30_000, 60_000, 180_000, 300_000];

/// V3-aligned consecutive upstream error / concurrency-conflict backoff bands.
pub const CONSECUTIVE_ERROR_BACKOFF_TABLE: &[(u32, Option<u32>, u64)] = &[
    (0, Some(0), 0),
    (1, Some(1), 2_000),
    (2, Some(2), 5_000),
    (3, None, 9_000),
];

/// V3-aligned local overload backoff bands used when `wait_until_slot = true`.
pub const LOCAL_OVERLOAD_BACKOFF_TABLE: &[(u32, Option<u32>, u64)] = &[
    (0, Some(0), 0),
    (1, Some(1), 15_000),
    (2, Some(2), 35_000),
    (3, None, 69_000),
];

/// Progressive backoff ladder (ms) while blocking for a saturated concurrency slot.
pub const SLOT_CONTENTION_BACKOFF_MS: &[u64] = &[250, 500, 1_000, 2_000, 5_000, 9_000];

/// Upstream HTTP statuses eligible for local overload backoff retries (`None` = transport error).
pub const LOCAL_OVERLOAD_RETRYABLE_STATUSES: &[Option<u16>] = &[
    None,
    Some(408),
    Some(429),
    Some(500),
    Some(502),
    Some(503),
    Some(504),
    Some(599),
];

/// Body markers indicating irrecoverable account/billing/daily-quota failure.
pub const IRRECOVERABLE_MARKERS: &[&str] = &[
    "user_inactive",
    "account_disabled",
    "account_suspended",
    "billing_disabled",
    "insufficient_quota",
    "invalid_api_key",
    "permission_error",
    "quota_exceeded",
    "daily_token_limit",
    "free_model_daily_token_limit",
    "unauthorized",
];

/// Body markers indicating upstream rate-limit or concurrency-slot rejection.
pub const CONCURRENCY_CONFLICT_MARKERS: &[&str] = &[
    "gateway_concurrency_limit",
    "gateway_queue_full",
    "rate_limit_error",
    "too many requests",
    "concurrency limit",
];

/// Body markers indicating request-scoped content policy rejection (health-neutral).
pub const CONTENT_POLICY_MARKERS: &[&str] = &[
    "content_policy_violation",
    "content_filter",
    "内容审计",
    "命中风险规则",
];

/// Body markers indicating request-scoped session turn-limit rejection (health-neutral).
pub const TURN_LIMIT_MARKERS: &[&str] = &["session_turn_limit_exceeded"];

/// Classified upstream failure category driving key/provider cooldown and retry backoff.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpstreamErrorKind {
    HealthNeutralRequestScoped,
    ModelNotFound,
    IrrecoverableAccountOrQuota,
    RateLimitOrConcurrencyConflict,
    ForbiddenKey,
    TransientUpstream,
}

/// Complete disposition emitted by [`classify_upstream_error`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UpstreamErrorDisposition {
    pub kind: UpstreamErrorKind,
    pub key_cooldown_ms: u64,
    pub provider_cooldown_floor_ms: u64,
    pub prefer_sibling_key: bool,
    pub apply_conflict_backoff: bool,
}

// Fact vector: [is_health_neutral, is_model_not_found, is_irrecoverable, is_rate_limit_or_conflict, is_forbidden].
// Mutually exclusive and exhaustive across all 2^5 = 32 combinations.
// @table:decisions id=v4.decisions.upstream_error_disposition object=ErrorSettlement hit=unique
pub const UPSTREAM_ERROR_DISPOSITION_PLA: &[FlagRow<UpstreamErrorKind, 5>] = &[
    FlagRow {
        when: [IS, ANY, ANY, ANY, ANY],
        out: UpstreamErrorKind::HealthNeutralRequestScoped,
    },
    FlagRow {
        when: [NOT, IS, ANY, ANY, ANY],
        out: UpstreamErrorKind::ModelNotFound,
    },
    FlagRow {
        when: [NOT, NOT, IS, ANY, ANY],
        out: UpstreamErrorKind::IrrecoverableAccountOrQuota,
    },
    FlagRow {
        when: [NOT, NOT, NOT, IS, ANY],
        out: UpstreamErrorKind::RateLimitOrConcurrencyConflict,
    },
    FlagRow {
        when: [NOT, NOT, NOT, NOT, IS],
        out: UpstreamErrorKind::ForbiddenKey,
    },
    FlagRow {
        when: [NOT, NOT, NOT, NOT, NOT],
        out: UpstreamErrorKind::TransientUpstream,
    },
];

// (kind, key_cooldown_ms, provider_cooldown_floor_ms, prefer_sibling_key, apply_conflict_backoff)
const UPSTREAM_DISPOSITION_SPEC_TABLE: &[(UpstreamErrorKind, u64, u64, bool, bool)] = &[
    (UpstreamErrorKind::HealthNeutralRequestScoped, 0, 0, false, false),
    (UpstreamErrorKind::ModelNotFound, 0, 30_000, false, false),
    (
        UpstreamErrorKind::IrrecoverableAccountOrQuota,
        1_800_000,
        1_800_000,
        true,
        false,
    ),
    (
        UpstreamErrorKind::RateLimitOrConcurrencyConflict,
        60_000,
        60_000,
        true,
        true,
    ),
    (UpstreamErrorKind::ForbiddenKey, 300_000, 300_000, true, false),
    (UpstreamErrorKind::TransientUpstream, 30_000, 30_000, false, false),
];

struct UpstreamDispositionPolicy;

impl V4L0FlagPlaPolicy<5> for UpstreamDispositionPolicy {
    type Decision = UpstreamErrorKind;

    fn pla_rows(&self) -> &'static [FlagRow<Self::Decision, 5>] {
        UPSTREAM_ERROR_DISPOSITION_PLA
    }
}

fn contains_any_marker(lower_body: &str, markers: &[&str]) -> bool {
    markers
        .iter()
        .fold(false, |acc, marker| logic::or(acc, lower_body.contains(*marker)))
}

fn lookup_band_ms(table: &[(u32, Option<u32>, u64)], ordinal: u32) -> u64 {
    lut::lookup_unique(table, |&(min_ord, max_ord, _)| {
        logic::and(
            cmp::ge(ordinal, min_ord),
            max_ord.is_none_or(|max| cmp::le(ordinal, max)),
        )
    })
    .map(|&(_, _, ms)| ms)
    .unwrap_or(0)
}

/// Resolve V3-aligned consecutive error / concurrency-conflict backoff delay (ms).
pub fn resolve_consecutive_error_backoff_ms(ordinal: u32) -> u64 {
    lookup_band_ms(CONSECUTIVE_ERROR_BACKOFF_TABLE, ordinal)
}

fn clamped_ladder_ms(ladder: &[u64], ordinal: u32, default_ms: u64) -> u64 {
    let last_idx = ladder.len().saturating_sub(1);
    let raw_idx = (ordinal.saturating_sub(1)) as usize;
    let clamped_idx = mux::mux2(cmp::lt(raw_idx, last_idx), raw_idx, last_idx);
    ladder.get(clamped_idx).copied().unwrap_or(default_ms)
}

/// Resolve V3-aligned local overload backoff delay (ms), honoring a non-empty `custom_ladder`.
pub fn resolve_local_overload_backoff_ms(ordinal: u32, custom_ladder: &[u64]) -> u64 {
    let zero_ord = cmp::eq(ordinal, 0);
    let has_custom = logic::not(custom_ladder.is_empty());
    let custom_ms = clamped_ladder_ms(custom_ladder, ordinal, 69_000);
    let default_ms = lookup_band_ms(LOCAL_OVERLOAD_BACKOFF_TABLE, ordinal);
    mux::mux2(zero_ord, 0, mux::mux2(has_custom, custom_ms, default_ms))
}

/// Resolve progressive slot-contention backoff delay (ms), honoring a non-empty `custom_ladder`.
pub fn resolve_slot_backoff_ms(ordinal: u32, custom_ladder: &[u64]) -> u64 {
    let ladder = mux::mux2(
        custom_ladder.is_empty(),
        SLOT_CONTENTION_BACKOFF_MS,
        custom_ladder,
    );
    mux::mux2(cmp::eq(ordinal, 0), 0, clamped_ladder_ms(ladder, ordinal, 9_000))
}

/// Return `true` when `status` is eligible for local overload backoff retries.
pub fn is_local_overload_retryable(status: Option<u16>) -> bool {
    LOCAL_OVERLOAD_RETRYABLE_STATUSES
        .iter()
        .fold(false, |acc, candidate| logic::or(acc, cmp::eq(*candidate, status)))
}

/// Compute escalated cooldown duration from `PROVIDER_COOLDOWN_LADDER_MS` floored at `floor_ms`.
pub fn escalated_cooldown_ms(streak: u32, floor_ms: u64) -> u64 {
    let ladder_ms = clamped_ladder_ms(PROVIDER_COOLDOWN_LADDER_MS, streak, 300_000);
    mux::mux2(cmp::gt(floor_ms, ladder_ms), floor_ms, ladder_ms)
}

/// Classify an upstream HTTP/transport failure into a V3-aligned cooldown and retry disposition.
pub fn classify_upstream_error(status: Option<u16>, body: &str) -> UpstreamErrorDisposition {
    let code = status.unwrap_or(0);
    let lower = body.to_ascii_lowercase();
    let is_content_policy = logic::and(
        cmp::eq(code, 403),
        contains_any_marker(&lower, CONTENT_POLICY_MARKERS),
    );
    let is_turn_limit = logic::and(
        cmp::eq(code, 400),
        contains_any_marker(&lower, TURN_LIMIT_MARKERS),
    );
    let is_health_neutral = logic::or(is_content_policy, is_turn_limit);
    let is_model_not_found = cmp::eq(code, 404);
    let is_irrecoverable = logic::or(
        logic::or(cmp::eq(code, 401), cmp::eq(code, 402)),
        contains_any_marker(&lower, IRRECOVERABLE_MARKERS),
    );
    let is_conflict_5xx = logic::and(
        logic::or(cmp::eq(code, 502), cmp::eq(code, 503)),
        contains_any_marker(&lower, CONCURRENCY_CONFLICT_MARKERS),
    );
    let is_rate_limit_or_conflict = logic::or(cmp::eq(code, 429), is_conflict_5xx);
    let is_forbidden = cmp::eq(code, 403);

    let kind = l0_decide_flag_pla(
        &UpstreamDispositionPolicy,
        Tagged {
            value: [
                is_health_neutral,
                is_model_not_found,
                is_irrecoverable,
                is_rate_limit_or_conflict,
                is_forbidden,
            ],
            payload: (),
        },
    )
    .map(|verdict| verdict.value)
    .unwrap_or(UpstreamErrorKind::TransientUpstream);

    let &(spec_kind, key_cooldown_ms, provider_cooldown_floor_ms, spec_sibling, apply_conflict_backoff) =
        lut::lookup_unique(UPSTREAM_DISPOSITION_SPEC_TABLE, |&(candidate, _, _, _, _)| {
            cmp::eq(candidate, kind)
        })
        .unwrap_or(&(UpstreamErrorKind::TransientUpstream, 30_000, 30_000, false, false));

    UpstreamErrorDisposition {
        kind: spec_kind,
        key_cooldown_ms,
        provider_cooldown_floor_ms,
        prefer_sibling_key: spec_sibling,
        apply_conflict_backoff,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backoff_ladders_and_cooldown_escalation_match_v3() {
        assert_eq!(resolve_consecutive_error_backoff_ms(0), 0);
        assert_eq!(resolve_consecutive_error_backoff_ms(1), 2_000);
        assert_eq!(resolve_consecutive_error_backoff_ms(2), 5_000);
        assert_eq!(resolve_consecutive_error_backoff_ms(9), 9_000);

        assert_eq!(resolve_local_overload_backoff_ms(0, &[]), 0);
        assert_eq!(resolve_local_overload_backoff_ms(1, &[]), 15_000);
        assert_eq!(resolve_local_overload_backoff_ms(2, &[]), 35_000);
        assert_eq!(resolve_local_overload_backoff_ms(3, &[]), 69_000);
        assert_eq!(resolve_local_overload_backoff_ms(1, &[50, 100]), 50);
        assert_eq!(resolve_local_overload_backoff_ms(5, &[50, 100]), 100);

        assert_eq!(resolve_slot_backoff_ms(0, &[]), 0);
        assert_eq!(resolve_slot_backoff_ms(1, &[]), 250);
        assert_eq!(resolve_slot_backoff_ms(3, &[]), 1_000);
        assert_eq!(resolve_slot_backoff_ms(9, &[]), 9_000);
        assert_eq!(resolve_slot_backoff_ms(1, &[20, 40]), 20);
        assert_eq!(resolve_slot_backoff_ms(5, &[20, 40]), 40);

        assert!(is_local_overload_retryable(None));
        assert!(is_local_overload_retryable(Some(429)));
        assert!(is_local_overload_retryable(Some(502)));
        assert!(!is_local_overload_retryable(Some(400)));
        assert!(!is_local_overload_retryable(Some(401)));

        assert_eq!(escalated_cooldown_ms(1, 0), 30_000);
        assert_eq!(escalated_cooldown_ms(2, 0), 60_000);
        assert_eq!(escalated_cooldown_ms(3, 0), 180_000);
        assert_eq!(escalated_cooldown_ms(4, 0), 300_000);
        assert_eq!(escalated_cooldown_ms(10, 0), 300_000);
        assert_eq!(escalated_cooldown_ms(1, 1_800_000), 1_800_000);
    }

    #[test]
    fn classify_upstream_error_handles_all_real_production_cases() {
        let inactive = classify_upstream_error(Some(401), r#"{"code":"USER_INACTIVE"}"#);
        assert_eq!(inactive.kind, UpstreamErrorKind::IrrecoverableAccountOrQuota);
        assert_eq!(inactive.key_cooldown_ms, 1_800_000);
        assert_eq!(inactive.provider_cooldown_floor_ms, 1_800_000);
        assert!(inactive.prefer_sibling_key);

        let daily = classify_upstream_error(Some(429), r#"{"code":"FREE_MODEL_DAILY_TOKEN_LIMIT"}"#);
        assert_eq!(daily.kind, UpstreamErrorKind::IrrecoverableAccountOrQuota);
        assert_eq!(daily.provider_cooldown_floor_ms, 1_800_000);

        let qfull = classify_upstream_error(Some(429), r#"{"code":"gateway_queue_full"}"#);
        assert_eq!(qfull.kind, UpstreamErrorKind::RateLimitOrConcurrencyConflict);
        assert_eq!(qfull.key_cooldown_ms, 60_000);
        assert!(qfull.apply_conflict_backoff);
        assert!(qfull.prefer_sibling_key);

        let conc502 = classify_upstream_error(Some(502), r#"{"code":"gateway_concurrency_limit"}"#);
        assert_eq!(conc502.kind, UpstreamErrorKind::RateLimitOrConcurrencyConflict);
        assert!(conc502.apply_conflict_backoff);

        let turn400 = classify_upstream_error(Some(400), r#"{"code":"session_turn_limit_exceeded"}"#);
        assert_eq!(turn400.kind, UpstreamErrorKind::HealthNeutralRequestScoped);
        assert_eq!(turn400.provider_cooldown_floor_ms, 0);
        assert!(!turn400.prefer_sibling_key);

        let policy403 = classify_upstream_error(Some(403), "content_policy_violation");
        assert_eq!(policy403.kind, UpstreamErrorKind::HealthNeutralRequestScoped);

        let forb403 = classify_upstream_error(Some(403), "forbidden");
        assert_eq!(forb403.kind, UpstreamErrorKind::ForbiddenKey);
        assert_eq!(forb403.key_cooldown_ms, 300_000);
        assert!(forb403.prefer_sibling_key);

        let nf404 = classify_upstream_error(Some(404), "model_not_found");
        assert_eq!(nf404.kind, UpstreamErrorKind::ModelNotFound);

        let tr = classify_upstream_error(None, "timeout");
        assert_eq!(tr.kind, UpstreamErrorKind::TransientUpstream);
        assert!(!tr.prefer_sibling_key);
        assert!(!tr.apply_conflict_backoff);

        let bad400 = classify_upstream_error(Some(400), "bad json");
        assert_eq!(bad400.kind, UpstreamErrorKind::TransientUpstream);
        assert!(!bad400.prefer_sibling_key);
    }
}
