use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RateLimitAction {
    IgnoreStale,
    CountOnly,
    StartShortTimer,
    StartBusinessRecovery,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RateLimitCountBucket {
    Any,
    BelowThreshold,
    AtThreshold,
    AboveThreshold,
    AtOrAboveThreshold,
}

impl RateLimitCountBucket {
    fn matches(self, count: u32, burst_threshold: u32) -> bool {
        match self {
            Self::Any => count >= 1,
            Self::BelowThreshold => count >= 1 && count < burst_threshold,
            Self::AtThreshold => count == burst_threshold,
            Self::AboveThreshold => count > burst_threshold,
            Self::AtOrAboveThreshold => count >= burst_threshold,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RateLimitSpanBucket {
    Any,
    WithinWindow,
    BeyondWindow,
}

impl RateLimitSpanBucket {
    fn matches(self, elapsed_ms: u64, window_ms: u64) -> bool {
        match self {
            Self::Any => true,
            Self::WithinWindow => elapsed_ms <= window_ms,
            Self::BeyondWindow => elapsed_ms > window_ms,
        }
    }
}

type RateLimitFacts = (
    RateLimitCountBucket,
    RateLimitSpanBucket,
    Option<bool>,
    Option<bool>,
);
type RateLimitRow = (bool, RateLimitFacts, RateLimitAction);

// Stale, prospective count, first-to-last span, probe active, short timer active, action.
// @table:decisions object=RateLimitEpisode module=provider-health
#[rustfmt::skip]
const RATE_LIMIT_RULES: &[RateLimitRow] = &[
    (true,  (RateLimitCountBucket::Any,               RateLimitSpanBucket::Any,          None,        None),        RateLimitAction::IgnoreStale),
    (false, (RateLimitCountBucket::Any,               RateLimitSpanBucket::Any,          Some(true),  None),        RateLimitAction::CountOnly),
    (false, (RateLimitCountBucket::BelowThreshold,    RateLimitSpanBucket::Any,          Some(false), None),        RateLimitAction::CountOnly),
    (false, (RateLimitCountBucket::AtThreshold,       RateLimitSpanBucket::BeyondWindow, Some(false), None),        RateLimitAction::CountOnly),
    (false, (RateLimitCountBucket::AboveThreshold,    RateLimitSpanBucket::BeyondWindow, Some(false), None),        RateLimitAction::StartBusinessRecovery),
    (false, (RateLimitCountBucket::AtOrAboveThreshold,RateLimitSpanBucket::WithinWindow, Some(false), Some(true)),  RateLimitAction::CountOnly),
    (false, (RateLimitCountBucket::AtOrAboveThreshold,RateLimitSpanBucket::WithinWindow, Some(false), Some(false)), RateLimitAction::StartShortTimer),
];

#[allow(clippy::too_many_arguments)]
fn decide_rate_limit_action(
    rows: &[RateLimitRow],
    stale: bool,
    count: u32,
    elapsed_ms: u64,
    probe_cooldown_active: bool,
    timer_active: bool,
    burst_threshold: u32,
    window_ms: u64,
) -> Result<RateLimitAction, table_fsm::DecisionError> {
    table_fsm::decide_one(
        rows,
        |(old, (counts, span, probe, timer), _)| {
            *old == stale
                && counts.matches(count, burst_threshold)
                && span.matches(elapsed_ms, window_ms)
                && probe.is_none_or(|active| active == probe_cooldown_active)
                && timer.is_none_or(|active| active == timer_active)
        },
        |row| row.2,
    )
}

impl V3ProviderRateLimitEpisode {
    pub(super) fn observe_http_429(
        &mut self,
        now_ms: u64,
        last_success_at_ms: Option<u64>,
        probe_cooldown_active: bool,
    ) -> bool {
        self.observe_http_429_with_rules(
            RATE_LIMIT_RULES,
            now_ms,
            last_success_at_ms,
            probe_cooldown_active,
        )
    }

    fn observe_http_429_with_rules(
        &mut self,
        rows: &[RateLimitRow],
        now_ms: u64,
        last_success_at_ms: Option<u64>,
        probe_cooldown_active: bool,
    ) -> bool {
        use RateLimitAction::*;
        let health_policy = routecodex_v3_config::internal::v3_internal_health_policy();
        // Older persisted episodes may have timestamps without any real 429.
        let (first, latest) = if self.real_429_count == 0 {
            (now_ms, now_ms)
        } else {
            (
                self.first_429_at_ms.unwrap_or(now_ms).min(now_ms),
                self.last_429_at_ms.unwrap_or(now_ms).max(now_ms),
            )
        };
        let count = self.real_429_count.saturating_add(1);
        let elapsed_ms = latest - first;
        let stale = last_success_at_ms.is_some_and(|success| now_ms < success);
        let timer_active = self.active_short_cooldown(latest).is_some();
        let action = decide_rate_limit_action(
            rows,
            stale,
            count,
            elapsed_ms,
            probe_cooldown_active,
            timer_active,
            health_policy.rate_limit_burst_threshold,
            health_policy.rate_limit_window_ms,
        )
        .expect("429 observation must select exactly one action");
        let start_recovery = match action {
            IgnoreStale => return false,
            CountOnly => false,
            StartShortTimer => {
                let duration_ms = health_policy.rate_limit_short_cooldown_ms;
                self.short_cooldown_until_ms = Some(latest.saturating_add(duration_ms));
                false
            }
            StartBusinessRecovery => true,
        };
        self.real_429_count = count;
        self.first_429_at_ms = Some(first);
        self.last_429_at_ms = Some(latest);
        start_recovery
    }

    pub(super) fn active_short_cooldown(&self, now_ms: u64) -> Option<u64> {
        self.short_cooldown_until_ms
            .filter(|until_ms| now_ms < *until_ms)
    }

    pub(super) fn reset_429_observations(&mut self) {
        self.real_429_count = 0;
        self.first_429_at_ms = None;
        self.last_429_at_ms = None;
    }
}

#[test]
fn rate_limit_actions_cover_window_edges_and_preserve_stale_observations() {
    for prior in [8, 9, 10, u32::MAX] {
        for now in [120_000, 120_001] {
            for probe_active in [false, true] {
                for timer in [None, Some(150_000)] {
                    let mut episode = V3ProviderRateLimitEpisode {
                        first_429_at_ms: Some(0),
                        last_429_at_ms: Some(100),
                        real_429_count: prior,
                        short_cooldown_until_ms: timer,
                        ..Default::default()
                    };
                    let before = episode.clone();
                    assert!(!episode.observe_http_429(now, Some(now + 1), probe_active));
                    assert_eq!(episode, before);
                    let start_recovery = episode.observe_http_429(now, Some(now), probe_active);
                    assert_eq!(
                        start_recovery,
                        prior >= 10 && now > 120_000 && !probe_active
                    );
                    assert_eq!(episode.real_429_count, prior.saturating_add(1));
                    assert_eq!(episode.last_429_at_ms, Some(now));
                    let expected_timer = match (prior, now, probe_active, timer) {
                        (9.., 120_000, false, None) => Some(135_000),
                        _ => timer,
                    };
                    assert_eq!(episode.short_cooldown_until_ms, expected_timer);
                }
            }
        }
    }
}

#[test]
fn rate_limit_table_mutation_controls_behavior_and_conflict_rejects_without_write() {
    let base = V3ProviderRateLimitEpisode {
        first_429_at_ms: Some(0),
        last_429_at_ms: Some(100),
        real_429_count: 9,
        short_cooldown_until_ms: None,
        ..Default::default()
    };

    // Baseline table: 10th 429 at 120_000 starts short timer without business recovery.
    let mut normal = base.clone();
    assert!(!normal.observe_http_429_with_rules(RATE_LIMIT_RULES, 120_000, None, false));
    assert_eq!(normal.short_cooldown_until_ms, Some(135_000));

    // Mutate only the matching table row -> same input triggers business recovery without short timer.
    let mut mutated_rules = RATE_LIMIT_RULES.to_vec();
    mutated_rules[6].2 = RateLimitAction::StartBusinessRecovery;
    let mut mutated = base.clone();
    assert!(mutated.observe_http_429_with_rules(&mutated_rules, 120_000, None, false));
    assert_eq!(mutated.short_cooldown_until_ms, None);

    // Overlapping/duplicate rule conflict is rejected by AppSDK table engine before any write.
    let mut ambiguous_rules = RATE_LIMIT_RULES.to_vec();
    ambiguous_rules.push(RATE_LIMIT_RULES[6]);
    let health_policy = routecodex_v3_config::internal::v3_internal_health_policy();
    assert_eq!(
        decide_rate_limit_action(
            &ambiguous_rules,
            false,
            10,
            120_000,
            false,
            false,
            health_policy.rate_limit_burst_threshold,
            health_policy.rate_limit_window_ms,
        ),
        Err(table_fsm::DecisionError::Ambiguous)
    );

    // Stale rejection leaves episode state untouched.
    let mut rejected = base.clone();
    assert!(!rejected.observe_http_429_with_rules(RATE_LIMIT_RULES, 120_000, Some(120_001), false));
    assert_eq!(rejected, base);
}

pub(super) fn accept_qualified_probe_success(
    state: &mut V3ProviderHealthState,
    key: &V3ProviderCooldownProbeKey,
    _now_ms: u64,
    qualified: bool,
) -> bool {
    let Some(history) = state.adaptive_history.get_mut(key) else {
        return true;
    };
    let Some(episode) = history.rate_limit_episode.as_mut() else {
        return true;
    };
    if !qualified {
        return false;
    }
    episode.reset_429_observations();
    episode.probe_required = false;
    history.rate_limit_episode = None;
    true
}
