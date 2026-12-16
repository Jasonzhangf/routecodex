use super::*;

impl V3ProviderSchedulingReader for V3ProviderHealthStore {
    fn scheduling_projection_for_interface(
        &self,
        key_ref: V3ProviderKeyRef<'_>,
        interface_id: &str,
        priority: i32,
        base_weight: u32,
        now_ms: u64,
    ) -> V3ProviderSchedulingProjection {
        let V3ProviderKeyRef {
            provider_id,
            auth_alias,
            model_id,
        } = key_ref;
        self.scheduling_projection_for_key_with_interface(
            key_ref,
            interface_id,
            priority,
            base_weight,
            now_ms,
        )
        .unwrap_or_else(|_| V3ProviderSchedulingProjection {
            provider_id: provider_id.to_string(),
            interface_id: interface_id.to_string(),
            auth_alias: auth_alias.to_string(),
            model_id: model_id.to_string(),
            priority,
            effective_priority: priority,
            score_milli: 0,
            base_weight,
            effective_weight_milli: 0,
            available: false,
            blocked_scopes: vec!["provider_key_health_projection_failed".to_string()],
            score_generation: 0,
        })
    }

    fn scheduling_cooldown_until_ms_for_interface(
        &self,
        key_ref: V3ProviderKeyRef<'_>,
        interface_id: &str,
    ) -> Option<u64> {
        self.cooldown_until_ms_for_key_with_interface(key_ref, interface_id)
    }

    fn scheduling_is_manual_hold_for_interface(
        &self,
        key_ref: V3ProviderKeyRef<'_>,
        interface_id: &str,
        now_ms: u64,
    ) -> bool {
        self.is_manual_cooldown_hold_for_interface(key_ref, interface_id, now_ms)
    }

    fn scheduling_has_manual_hold_entry_for_interface(
        &self,
        key_ref: V3ProviderKeyRef<'_>,
        interface_id: &str,
    ) -> bool {
        self.has_manual_cooldown_hold_entry_for_interface(key_ref, interface_id)
    }

    fn scheduling_projection(
        &self,
        provider_id: &str,
        auth_alias: &str,
        model_id: &str,
        priority: i32,
        base_weight: u32,
        now_ms: u64,
    ) -> V3ProviderSchedulingProjection {
        self.scheduling_projection_for_key(
            provider_id,
            auth_alias,
            model_id,
            priority,
            base_weight,
            now_ms,
        )
        .unwrap_or_else(|_| V3ProviderSchedulingProjection {
            provider_id: provider_id.to_string(),
            interface_id: "default".to_string(),
            auth_alias: auth_alias.to_string(),
            model_id: model_id.to_string(),
            priority,
            effective_priority: priority,
            score_milli: 0,
            base_weight,
            effective_weight_milli: 0,
            available: false,
            blocked_scopes: vec!["provider_key_health_projection_failed".to_string()],
            score_generation: 0,
        })
    }
}

pub(super) fn key_health_projection(
    state: &V3ProviderHealthState,
    key: &V3ProviderCooldownProbeKey,
    now_ms: u64,
) -> V3ProviderKeyHealthProjection {
    let history = state.adaptive_history.get(key);
    let cooldown_until_ms = history
        .and_then(|history| history.rate_limit_episode.as_ref())
        .and_then(|episode| {
            episode
                .not_before_ms
                .or_else(|| episode.active_short_cooldown(now_ms))
        })
        .or_else(|| {
            state
                .provider_cooldown_probes
                .get(key)
                .and_then(|probe| probe.blocked_until_ms.or(probe.next_probe_at_ms))
        });
    let cooldown = key_blocks_availability(state, key, now_ms);
    V3ProviderKeyHealthProjection {
        provider_id: key.provider_id.clone(),
        interface_id: key.interface_id.clone(),
        auth_alias: key.auth_alias.clone().unwrap_or_default(),
        model_id: key.model_id.clone().unwrap_or_default(),
        score_milli: history.map_or(
            routecodex_v3_config::internal::v3_internal_health_policy().initial_score_milli,
            |history| history.score_milli,
        ),
        failure_streak: history.map_or(0, |history| {
            history
                .failure_streak
                .max(history.http_403_streak)
                .max(history.auth_quota_streak)
                .max(
                    history
                        .rate_limit_episode
                        .as_ref()
                        .map_or(0, |e| e.real_429_count),
                )
        }),
        success_streak: history.map_or(0, |history| history.success_streak),
        cooldown,
        cooldown_until_ms,
        available: !cooldown && cooldown_until_ms.is_none_or(|deadline| deadline <= now_ms),
        score_generation: history.map_or(0, |history| history.score_generation),
    }
}

pub(super) fn record_health_delta(history: &mut V3ProviderAdaptiveHistory, delta: i32) {
    let [min_score, max_score] =
        routecodex_v3_config::internal::v3_internal_health_policy().score_clamp_milli;
    history.score_milli = (i64::from(history.score_milli) + i64::from(delta))
        .clamp(i64::from(min_score), i64::from(max_score)) as u32;
}

/// A cooled identity can be selected for a business recovery trial after the
/// minimum and cadence pass. Acquisition still checks ownership under the lock.
pub(super) fn key_blocks_availability(
    state: &V3ProviderHealthState,
    key: &V3ProviderCooldownProbeKey,
    now_ms: u64,
) -> bool {
    if state
        .adaptive_history
        .get(key)
        .and_then(|history| history.rate_limit_episode.as_ref())
        .is_some_and(|episode| {
            (episode.probe_required && !state.provider_cooldown_probes.contains_key(key))
                || episode.not_before_ms.is_some_and(|until| now_ms < until)
                || episode.active_short_cooldown(now_ms).is_some()
        })
    {
        return true;
    }
    let Some(probe) = state.provider_cooldown_probes.get(key) else {
        return false;
    };
    if key.model_id.is_none() && state.auth_key_cooldowns.contains_key(key) {
        return probe
            .blocked_until_ms
            .is_some_and(|deadline| deadline > now_ms);
    }
    if !probe.requires_business_trial
        || probe.cooldown_cause
            == Some(crate::global_cooldown::V3ProviderCooldownFailureClass::RateLimit)
    {
        // Stage 1 (30m) and short 429 holds remain timer-only and never become
        // exclusive business-recovery trials.
        return probe
            .blocked_until_ms
            .is_some_and(|deadline| deadline > now_ms);
    }
    probe.active_probe.is_some()
        || probe
            .next_probe_at_ms
            .is_some_and(|deadline| deadline > now_ms)
        || probe
            .blocked_until_ms
            .is_some_and(|deadline| deadline > now_ms)
}

pub(super) fn provider_failure_session_scope_label(key: &V3ProviderFailureSessionKey) -> String {
    format!(
        "provider_failure_session:{}:{}:{}:{}",
        key.server_id, key.routing_group, key.session_id, key.provider_runtime_identity
    )
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum SessionExpiry {
    Hold,
    Continue,
    Reset,
}

// One listener/session/identity owns both records. Expiry ends its entire
// failure episode. Idle eviction applies only to a streak without a cooldown.
pub(super) fn session_expiry(
    cooldown: Option<&V3ProviderCooldown>,
    failure: Option<&V3ProviderConsecutiveFailure>,
    now_ms: u64,
) -> SessionExpiry {
    use routecodex_v3_config::table_fsm::find_rule;
    use SessionExpiry::{Continue, Hold, Reset};

    const SESSION_STATE_IDLE_TTL_MS: u64 = 30 * 60_000;
    let due = cooldown.map(|entry| entry.until_ms.is_some_and(|until| until <= now_ms));
    let idle = failure.is_some_and(|entry| {
        entry
            .last_failure_at_ms
            .saturating_add(SESSION_STATE_IDLE_TTL_MS)
            <= now_ms
    });
    // @table:decisions object=SessionExpiry module=provider-health
    const PLAN: &[(Option<bool>, bool, SessionExpiry)] = &[
        (None, false, Continue),
        (None, true, Reset),
        (Some(false), false, Hold),
        (Some(false), true, Hold),
        (Some(true), false, Reset),
        (Some(true), true, Reset),
    ];
    find_rule(PLAN, |row| (row.0, row.1) == (due, idle))
        .expect("session expiry rules must not overlap")
        .expect("session expiry rules must cover each observation")
        .2
}

fn expired_session_keys(
    state: &V3ProviderHealthState,
    now_ms: u64,
) -> impl Iterator<Item = &V3ProviderFailureSessionKey> {
    let cooldowns = state
        .cooldowns
        .iter()
        .map(|(key, cooldown)| (key, Some(cooldown), state.consecutive_failures.get(key)));
    let streaks = state
        .consecutive_failures
        .iter()
        .filter(|(key, _)| !state.cooldowns.contains_key(*key))
        .map(|(key, failure)| (key, None, Some(failure)));
    cooldowns
        .chain(streaks)
        .filter_map(move |(key, cooldown, failure)| {
            (session_expiry(cooldown, failure, now_ms) == SessionExpiry::Reset).then_some(key)
        })
}

pub(super) fn retire_expired_timer_cooldown_if_due(
    state: &mut V3ProviderHealthState,
    key: &V3ProviderCooldownProbeKey,
    now_ms: u64,
) -> bool {
    let probe_expired = state
        .provider_cooldown_probes
        .get(key)
        .is_some_and(|probe| {
            !probe.requires_business_trial && probe.blocked_until_ms.is_some_and(|u| u <= now_ms)
        });
    let stage1_expired = state
        .adaptive_history
        .get(key)
        .and_then(|history| history.stage1_until_ms)
        .is_some_and(|until| until <= now_ms);
    if !probe_expired && !stage1_expired {
        return false;
    }
    if probe_expired {
        state.provider_cooldown_probes.remove(key);
    }
    if let Some(history) = state.adaptive_history.get_mut(key) {
        history.stage1_until_ms = None;
        history.failure_streak = 0;
        history.http_403_streak = 0;
        history.auth_quota_streak = 0;
        history.policy_streaks.clear();
        if let Some(episode) = history.rate_limit_episode.as_mut() {
            episode.not_before_ms = None;
            episode.failure_count = 0;
            episode.failure_streak_is_http_403 = false;
            episode.failure_streak_is_auth_quota = false;
        }
    }
    true
}

pub(super) fn has_expired_session_state(state: &V3ProviderHealthState, now_ms: u64) -> bool {
    expired_session_keys(state, now_ms).next().is_some()
        || state.provider_cooldown_probes.values().any(|probe_state| {
            probe_state.active_probe.is_none()
                && (!probe_state.requires_business_trial || probe_state.next_probe_at_ms.is_none())
                && probe_state
                    .blocked_until_ms
                    .is_none_or(|blocked_until_ms| blocked_until_ms <= now_ms)
        })
}

pub(super) fn remove_expired_session_state(state: &mut V3ProviderHealthState, now_ms: u64) {
    // Recheck after upgrading the lock before dropping either half of an episode.
    let expired: Vec<_> = expired_session_keys(state, now_ms).cloned().collect();
    for key in expired {
        state.cooldowns.remove(&key);
        state.consecutive_failures.remove(&key);
    }
    let expired_timer_keys: Vec<_> = state
        .provider_cooldown_probes
        .iter()
        .filter(|(_, probe_state)| {
            probe_state.active_probe.is_none()
                && !probe_state.requires_business_trial
                && probe_state
                    .blocked_until_ms
                    .is_some_and(|blocked_until_ms| blocked_until_ms <= now_ms)
        })
        .map(|(key, _)| key.clone())
        .collect();
    for key in expired_timer_keys {
        retire_expired_timer_cooldown_if_due(state, &key, now_ms);
    }
    // provider 级冷却探针状态独立于 session 冷却：冷却期、待探期、探针
    // 执行中都保留，只有 `complete_provider_business_recovery_success_with_permit` /
    // `complete_provider_business_recovery_success_in_session` 清除。
    state.provider_cooldown_probes.retain(|_, probe_state| {
        probe_state.active_probe.is_some()
            || (probe_state.requires_business_trial && probe_state.next_probe_at_ms.is_some())
            || probe_state
                .blocked_until_ms
                .is_some_and(|blocked_until_ms| blocked_until_ms > now_ms)
    });
}

pub(super) fn provider_key_label(
    provider_id: &str,
    interface_id: &str,
    auth_alias: Option<&str>,
    model_id: Option<&str>,
) -> String {
    format!(
        "{}:{}:{}:{}",
        provider_id,
        interface_id,
        auth_alias.unwrap_or("-"),
        model_id.unwrap_or("-")
    )
}

pub(super) fn provider_failure_session_key_for_interface(
    failure_session_scope: &V3ProviderFailureSessionScope,
    provider_id: &str,
    interface_id: &str,
    auth_alias: Option<&str>,
    model_id: Option<&str>,
) -> V3ProviderFailureSessionKey {
    V3ProviderFailureSessionKey {
        server_id: failure_session_scope.server_id().to_string(),
        routing_group: failure_session_scope.routing_group().to_string(),
        session_id: failure_session_scope.session_id().to_string(),
        provider_id: provider_id.to_string(),
        interface_id: interface_id.to_string(),
        auth_alias: auth_alias.map(str::to_string),
        model_id: model_id.map(str::to_string),
        provider_runtime_identity: provider_key_label(
            provider_id,
            interface_id,
            auth_alias,
            model_id,
        ),
    }
}

pub(super) fn record_adaptive_success(
    state: &mut V3ProviderHealthState,
    key: &V3ProviderCooldownProbeKey,
    now_ms: u64,
) {
    let recovery_ms = state
        .provider_cooldown_probes
        .get(key)
        .map(|probe| now_ms.saturating_sub(probe.cooldown_started_at_ms));
    let history = state.adaptive_history.entry(key.clone()).or_default();
    if let Some(recovery_ms) = recovery_ms {
        history.recovery_ewma_ms = Some(match history.recovery_ewma_ms {
            Some(previous) => previous.saturating_mul(4).saturating_add(recovery_ms) / 5,
            None => recovery_ms,
        });
    }
    history.probe_failure_count = 0;
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum SuccessSource {
    PartialIdentity,
    OrdinaryBusiness,
    BusinessTrial,
}

pub(super) fn settle_success_counts(
    history: &mut V3ProviderAdaptiveHistory,
    source: SuccessSource,
) {
    use routecodex_v3_config::table_fsm::{decide, Mode};
    use SuccessSource::*;
    #[derive(Clone, Copy)]
    enum StreakReset {
        AllFailures,
        GeneralFailures,
    }
    #[derive(Clone, Copy)]
    enum SuccessStreak {
        Preserve,
        Increment,
        Restart,
    }
    use StreakReset::*;
    use SuccessStreak::*;
    // @table:decisions object=ProviderSuccessCounts module=provider-health
    #[rustfmt::skip]
    const RULES: &[(SuccessSource, (StreakReset, SuccessStreak))] = &[
        (PartialIdentity,  (GeneralFailures, Preserve)),
        (OrdinaryBusiness, (AllFailures, Increment)),
        (BusinessTrial,    (AllFailures, Restart)),
    ];
    let (reset, success) = decide(RULES, Mode::Unique, |row| row.0 == source, |row| Ok(row.1))
        .expect("each provider success source requires one counter plan")[0];
    history.attempts = 0;
    history.failures = 0;
    history.failure_streak = 0;
    history.failure_fingerprint = None;
    if let AllFailures = reset {
        history.http_403_streak = 0;
        history.auth_quota_streak = 0;
        history.policy_streaks.clear();
    }
    history.success_streak = match success {
        Preserve => history.success_streak,
        Increment => history.success_streak.saturating_add(1),
        Restart => 1,
    };
}

/// Acquisition ownership and episode identity are verified under the same
/// write lock by the caller. A diagnostic may release its slot but cannot
/// settle an episode that requires a successful business attempt.
pub(super) fn allows_episode_settlement(
    state: &V3ProviderHealthState,
    key: &V3ProviderCooldownProbeKey,
    permit: Option<&V3ProviderHealthProbePermit>,
    now_ms: u64,
) -> bool {
    use V3ProviderProbePurpose::*;
    let trial_required = state
        .adaptive_history
        .get(key)
        .and_then(|history| history.rate_limit_episode.as_ref())
        .is_some_and(|episode| {
            episode.probe_required || episode.not_before_ms.is_some_and(|until| now_ms < until)
        })
        || state
            .provider_cooldown_probes
            .get(key)
            .is_some_and(|probe| {
                probe.requires_business_trial
                    || probe.blocked_until_ms.is_some_and(|until| now_ms < until)
            });
    let purpose = permit.map(V3ProviderHealthProbePermit::purpose);
    // @table:decisions object=ProviderEpisodeSettlement module=provider-health
    const RULES: &[(Option<V3ProviderProbePurpose>, bool, bool)] = &[
        (None, true, false),
        (Some(BusinessRecovery), true, true),
        (None, false, true),
        (Some(BusinessRecovery), false, true),
    ];
    table_fsm::decide_one(
        RULES,
        |row| (row.0, row.1) == (purpose, trial_required),
        |row| row.2,
    )
    .expect("each episode and completion source has one settlement rule")
}

pub(super) fn complete_provider_probe_success_at_generation(
    state: &mut V3ProviderHealthState,
    key: &V3ProviderCooldownProbeKey,
    now_ms: u64,
    expected_generation: Option<u64>,
    source: SuccessSource,
) -> Result<bool, String> {
    let current_generation = state
        .adaptive_history
        .get(key)
        .map_or(0, |history| history.score_generation);
    if let Some(expected_generation) = expected_generation {
        if expected_generation != current_generation {
            return Ok(false);
        }
    }

    if !rate_limit::accept_qualified_probe_success(
        state,
        key,
        now_ms,
        expected_generation.is_some(),
    ) {
        return Ok(false);
    }

    record_adaptive_success(state, key, now_ms);
    if let Some(history) = state.adaptive_history.get_mut(key) {
        settle_success_counts(history, source);
        history.cooldown_stage = 0;
        history.stage1_until_ms = None;
        history.score_milli =
            routecodex_v3_config::internal::v3_internal_health_policy().initial_score_milli;
        history.last_success_at_ms = Some(now_ms);
        history.score_generation = history.score_generation.saturating_add(1);
    }
    if let Some(model_id) = key.model_id.as_deref() {
        state
            .provider_correlations
            .remove(&crate::global_cooldown::V3ProviderCorrelationKey {
                provider_id: key.provider_id.clone(),
                interface_id: key.interface_id.clone(),
                model_id: model_id.to_string(),
            });
    }

    state.provider_cooldown_probes.remove(key);
    state.auth_key_cooldowns.remove(key);
    Ok(true)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn upsert_provider_cooldown_probe_with_interval(
    state: &mut V3ProviderHealthState,
    provider_id: &str,
    interface_id: &str,
    auth_alias: Option<&str>,
    model_id: Option<&str>,
    now_ms: u64,
    blocked_until_ms: u64,
    probe_interval_ms: u64,
    long_probe_backoff: bool,
    advisory_probe: bool,
) {
    // 已有 probe 在途时保留 in-flight 标记：并发失败 re-upsert 不得清掉
    // 单飞锁，否则会并发启动第二个 probe。
    let existing = state
        .provider_cooldown_probes
        .get(&provider_cooldown_probe_key_for_interface(
            provider_id,
            interface_id,
            auth_alias,
            model_id,
        ));
    let active_probe = existing.and_then(|probe_state| probe_state.active_probe);
    let existing_probe_failure_count =
        existing.map_or(0, |probe_state| probe_state.probe_failure_count);
    let existing_probe_interval_ms = existing.map(|probe_state| probe_state.probe_interval_ms);
    let existing_blocked_until_ms = existing.and_then(|probe_state| probe_state.blocked_until_ms);
    let max_probe_interval_ms = existing
        .and_then(|probe_state| probe_state.max_probe_interval_ms)
        .or_else(|| {
            state
                .failure_policies
                .get(provider_id)
                .and_then(|policy| policy.max_probe_interval_ms)
        });
    let probe_interval_ms = existing_probe_interval_ms.unwrap_or(probe_interval_ms);
    let probe_interval_ms = probe_interval_ms.clamp(1, MAX_PROBE_INTERVAL_MS);
    let probe_interval_ms = max_probe_interval_ms
        .map(|maximum| probe_interval_ms.min(maximum))
        .unwrap_or(probe_interval_ms);
    let blocked_until_ms = existing_blocked_until_ms
        .map(|existing| existing.max(blocked_until_ms))
        .unwrap_or(blocked_until_ms);
    state.provider_cooldown_probes.insert(
        provider_cooldown_probe_key_for_interface(provider_id, interface_id, auth_alias, model_id),
        V3ProviderCooldownProbeState {
            // A new failure owns the cooldown state it creates. The 429 caller
            // re-stamps `RateLimit` right after this upsert, so inheriting a
            // previous cause here would let a later non-429 failure keep the
            // bounded rate-limit marker and lose its probe-owned window.
            cooldown_cause: None,
            blocked_until_ms: Some(blocked_until_ms),
            next_probe_at_ms: Some(now_ms.saturating_add(probe_interval_ms.max(1))),
            probe_interval_ms,
            max_probe_interval_ms,
            probe_failure_count: existing_probe_failure_count,
            long_probe_backoff,
            observed_attempts: 0,
            observed_failures: 0,
            recovery_ewma_ms: existing.and_then(|probe_state| probe_state.recovery_ewma_ms),
            cooldown_started_at_ms: now_ms,
            active_probe,
            probe_model_id: model_id.map(str::to_string),
            advisory_probe,
            manual_hold: false,
            requires_business_trial: true,
        },
    );
}
