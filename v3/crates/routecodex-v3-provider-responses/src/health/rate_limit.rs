use super::*;
use crate::key_health::V3ProviderRateLimitProbeDisposition;

const RATE_LIMIT_BURST_THRESHOLD: u32 = 10;
const RATE_LIMIT_WINDOW_MS: u64 = 120_000;

#[derive(Clone, Copy)]
enum RateLimitAction {
    IgnoreStale,
    CountOnly,
    StartShortTimer,
    StartBusinessRecovery,
}

impl V3ProviderRateLimitEpisode {
    pub(super) fn observe_http_429(
        &mut self,
        now_ms: u64,
        last_success_at_ms: Option<u64>,
        probe_cooldown_active: bool,
    ) -> bool {
        use std::ops::RangeInclusive;
        use RateLimitAction::*;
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
        const ANY_COUNT: RangeInclusive<u32> = 1..=u32::MAX;
        const EARLY: RangeInclusive<u32> = 1..=RATE_LIMIT_BURST_THRESHOLD - 1;
        const AT: RangeInclusive<u32> = RATE_LIMIT_BURST_THRESHOLD..=RATE_LIMIT_BURST_THRESHOLD;
        const AFTER: RangeInclusive<u32> = RATE_LIMIT_BURST_THRESHOLD + 1..=u32::MAX;
        const AT_OR_AFTER: RangeInclusive<u32> = RATE_LIMIT_BURST_THRESHOLD..=u32::MAX;
        const ANY_SPAN: RangeInclusive<u64> = 0..=u64::MAX;
        const WITHIN: RangeInclusive<u64> = 0..=RATE_LIMIT_WINDOW_MS;
        const BEYOND: RangeInclusive<u64> = RATE_LIMIT_WINDOW_MS + 1..=u64::MAX;
        type Facts = (
            RangeInclusive<u32>,
            RangeInclusive<u64>,
            Option<bool>,
            Option<bool>,
        );
        // Stale, prospective count, first-to-last span, probe active, short timer active, action.
        // @table:decisions object=RateLimitEpisode module=provider-health
        #[rustfmt::skip]
        const ROWS: [(bool, Facts, RateLimitAction); 7] = [
            (true,  (ANY_COUNT,   ANY_SPAN, None,        None),        IgnoreStale),
            (false, (ANY_COUNT,   ANY_SPAN, Some(true),  None),        CountOnly),
            (false, (EARLY,       ANY_SPAN, Some(false), None),        CountOnly),
            (false, (AT,          BEYOND,   Some(false), None),        CountOnly),
            (false, (AFTER,       BEYOND,   Some(false), None),        StartBusinessRecovery),
            (false, (AT_OR_AFTER, WITHIN,   Some(false), Some(true)),  CountOnly),
            (false, (AT_OR_AFTER, WITHIN,   Some(false), Some(false)), StartShortTimer),
        ];
        let action = table_fsm::decide_one(
            &ROWS,
            |(old, (counts, span, probe, timer), _)| {
                *old == stale
                    && counts.contains(&count)
                    && span.contains(&elapsed_ms)
                    && probe.is_none_or(|active| active == probe_cooldown_active)
                    && timer.is_none_or(|active| active == timer_active)
            },
            |row| row.2,
        )
        .expect("429 observation must select exactly one action");
        let start_recovery = match action {
            IgnoreStale => return false,
            CountOnly => false,
            StartShortTimer => {
                let duration_ms = routecodex_v3_config::internal::v3_internal_health_policy()
                    .rate_limit_short_cooldown_ms;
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

impl V3ProviderHealthStore {
    /// Compatibility entry for the retired elapsed-429 policy.
    ///
    /// The shared Store now owns all real provider failure counting. A probe
    /// status must remain with the normal probe completion path so this
    /// compatibility method cannot create, extend, reclassify, or clear a
    /// business cooldown.
    pub fn record_provider_rate_limit_probe_status_with_permit(
        &self,
        permit: &V3ProviderHealthProbePermit,
        status: u16,
        action: &V3ProviderFailureAction,
        now_ms: u64,
    ) -> Result<V3ProviderRateLimitProbeDisposition, String> {
        let _ = action;
        let key = provider_cooldown_probe_key_for_interface(
            permit.provider_id(),
            permit.interface_id(),
            permit.auth_alias(),
            permit.model_id(),
        );
        let state = self.state.read().map_err(|error| error.to_string())?;
        let owns = match permit.purpose() {
            V3ProviderProbePurpose::CooldownRecovery | V3ProviderProbePurpose::BusinessRecovery => {
                state
                    .provider_cooldown_probes
                    .get(&key)
                    .is_some_and(|probe| probe.active_probe == Some(permit.acquisition_id))
            }
            V3ProviderProbePurpose::PrecoolObservation => {
                state.precool_observation_probes.get(&key) == Some(&permit.acquisition_id)
            }
        };
        let generation = state
            .adaptive_history
            .get(&key)
            .map_or(0, |history| history.score_generation);
        if !owns || generation != permit.expected_generation() {
            return Ok(V3ProviderRateLimitProbeDisposition::Superseded);
        }
        drop(state);

        if permit.purpose() == V3ProviderProbePurpose::PrecoolObservation {
            if (200..=299).contains(&status) {
                self.complete_provider_precool_observation_with_permit(permit)
                    .map_err(|error| error.to_string())?;
            } else {
                self.cancel_provider_cooldown_probe(permit)
                    .map_err(|error| error.to_string())?;
            }
            return Ok(V3ProviderRateLimitProbeDisposition::NotApplicable);
        }

        if (200..=299).contains(&status) {
            let recovered = self
                .complete_provider_cooldown_probe_success_if_current_with_permit(permit, now_ms)
                .map_err(|error| error.to_string())?;
            return Ok(if recovered {
                V3ProviderRateLimitProbeDisposition::Reclassified
            } else {
                V3ProviderRateLimitProbeDisposition::Retained
            });
        }

        self.complete_provider_cooldown_probe_failure_with_permit(permit, now_ms)
            .map_err(|error| error.to_string())?;
        Ok(V3ProviderRateLimitProbeDisposition::Retained)
    }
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
