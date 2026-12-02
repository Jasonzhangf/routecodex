use serde::{Deserialize, Serialize};

/// Request-local recovery selected before settling a candidate failure.
/// Executing the action belongs to Provider, never to this pure policy module.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum V3AttemptRecoveryAction {
    None,
    StripUnsupportedOptionalParameter { path: String },
    RefreshOAuth,
}

/// Compiled control-plane policy constants for provider health, cooldowns,
/// active-key queue transitions, and session error pacing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompiledHealthAndQueuePolicy {
    pub rate_limit_429_score_delta_milli: i32,
    pub success_recovery_delta_milli: i32,
    pub score_clamp_milli: (u16, u16),
    pub rate_limit_cooldown_cap_ms: u64,
    pub rate_limit_default_cooldown_ms: u64,
    pub recoverable_5xx_streak_threshold: u8,
    pub recoverable_5xx_cooldown_ms: u64,
    pub auth_quota_401_402_403_streak_threshold: u8,
    pub auth_quota_cooldown_ms: u64,
    pub active_key_failure_streak_threshold: u8,
    pub remote_sse_first_frame_max_ms: u64,
    pub same_session_consecutive_error_delay_ms: u64,
}

impl Default for CompiledHealthAndQueuePolicy {
    fn default() -> Self {
        Self {
            rate_limit_429_score_delta_milli: -30,
            success_recovery_delta_milli: 25,
            score_clamp_milli: (10, 150),
            rate_limit_cooldown_cap_ms: 60_000,
            rate_limit_default_cooldown_ms: 15_000,
            recoverable_5xx_streak_threshold: 10,
            recoverable_5xx_cooldown_ms: 3_600_000,
            auth_quota_401_402_403_streak_threshold: 5,
            auth_quota_cooldown_ms: 3_600_000,
            active_key_failure_streak_threshold: 4,
            remote_sse_first_frame_max_ms: 120_000,
            same_session_consecutive_error_delay_ms: 2_000,
        }
    }
}

impl CompiledHealthAndQueuePolicy {
    pub fn validate(&self) -> Result<(), String> {
        if self.rate_limit_429_score_delta_milli > -30 {
            return Err(format!(
                "rate_limit_429_score_delta_milli ({}) must be <= -30",
                self.rate_limit_429_score_delta_milli
            ));
        }
        if self.rate_limit_cooldown_cap_ms > 60_000 {
            return Err(format!(
                "rate_limit_cooldown_cap_ms ({}) must be <= 60000",
                self.rate_limit_cooldown_cap_ms
            ));
        }
        if self.rate_limit_default_cooldown_ms > self.rate_limit_cooldown_cap_ms {
            return Err(format!(
                "rate_limit_default_cooldown_ms ({}) exceeds cap ({})",
                self.rate_limit_default_cooldown_ms, self.rate_limit_cooldown_cap_ms
            ));
        }
        if self.score_clamp_milli.0 >= self.score_clamp_milli.1 {
            return Err("score_clamp_milli min must be < max".to_string());
        }
        if self.remote_sse_first_frame_max_ms > 120_000 {
            return Err(format!(
                "remote_sse_first_frame_max_ms ({}) must be <= 120000",
                self.remote_sse_first_frame_max_ms
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CooldownKind {
    RateLimit429,
    Recoverable5xx,
    AuthQuota,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IdentityHealthState {
    pub score_milli: u16,
    pub rate_limit_first_at_ms: Option<u64>,
    pub recoverable_5xx_streak: u8,
    pub auth_quota_streak: u8,
    pub cooldown_until_ms: Option<u64>,
    pub cooldown_kind: Option<CooldownKind>,
}

impl Default for IdentityHealthState {
    fn default() -> Self {
        Self {
            score_milli: 100,
            rate_limit_first_at_ms: None,
            recoverable_5xx_streak: 0,
            auth_quota_streak: 0,
            cooldown_until_ms: None,
            cooldown_kind: None,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActiveKeyQueueState {
    pub consecutive_failures: u8,
    pub held: bool,
    pub moved_to_tail: bool,
    pub session_preferences_invalidated: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TypedAttemptOutcome {
    Success,
    Http429,
    Http5xx { status: u16 },
    AuthQuota { status: u16 },
    TimeoutOrTransport,
    LocalPreSendOrClientCancel,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CandidateAction {
    Accept,
    SwitchNext,
    Delay2sThenSwitch,
    ExhaustedTerminateTransport,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PolicyDiagnosticEvent {
    ScoreAdjusted { from: u16, to: u16 },
    CooldownEntered { kind: CooldownKind, until_ms: u64 },
    CooldownCleared,
    ActiveKeyQueueTransition { streak: u8 },
    FinalCandidateHealthNeutral,
}

pub struct IdentityPolicyInput<'a> {
    pub now_ms: u64,
    pub is_final_or_sole_candidate: bool,
    pub has_untried_normal_successor: bool,
    pub same_session_consecutive_error: bool,
    pub current_health: &'a IdentityHealthState,
    pub current_queue: &'a ActiveKeyQueueState,
    pub outcome: &'a TypedAttemptOutcome,
    pub policy: &'a CompiledHealthAndQueuePolicy,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdentityPolicyDecision {
    pub next_health: IdentityHealthState,
    pub next_queue: ActiveKeyQueueState,
    pub candidate_action: CandidateAction,
    pub diagnostic_event: Option<PolicyDiagnosticEvent>,
}

fn clamp_score(score: i32, bounds: (u16, u16)) -> u16 {
    score.clamp(i32::from(bounds.0), i32::from(bounds.1)) as u16
}

/// Pure, zero-I/O, zero-lock state transition operator for provider identity
/// health, cooldowns, active-key queue streaks, and candidate switching.
pub fn evaluate_identity_policy(input: IdentityPolicyInput<'_>) -> IdentityPolicyDecision {
    let mut next_health = input.current_health.clone();
    let mut next_queue = input.current_queue.clone();

    match *input.outcome {
        TypedAttemptOutcome::Success => {
            let had_cooldown = next_health.cooldown_until_ms.is_some();
            let prev_score = next_health.score_milli;
            next_health.score_milli = clamp_score(
                i32::from(prev_score) + input.policy.success_recovery_delta_milli,
                input.policy.score_clamp_milli,
            );
            next_health.rate_limit_first_at_ms = None;
            next_health.recoverable_5xx_streak = 0;
            next_health.auth_quota_streak = 0;
            next_health.cooldown_until_ms = None;
            next_health.cooldown_kind = None;

            next_queue = ActiveKeyQueueState::default();

            let diagnostic_event = if had_cooldown {
                Some(PolicyDiagnosticEvent::CooldownCleared)
            } else if next_health.score_milli != prev_score {
                Some(PolicyDiagnosticEvent::ScoreAdjusted {
                    from: prev_score,
                    to: next_health.score_milli,
                })
            } else {
                None
            };

            return IdentityPolicyDecision {
                next_health,
                next_queue,
                candidate_action: CandidateAction::Accept,
                diagnostic_event,
            };
        }
        TypedAttemptOutcome::LocalPreSendOrClientCancel => {
            // Client cancellation and pre-send local failures are health- and queue-neutral.
            return IdentityPolicyDecision {
                next_health,
                next_queue,
                candidate_action: if input.is_final_or_sole_candidate {
                    CandidateAction::ExhaustedTerminateTransport
                } else {
                    CandidateAction::SwitchNext
                },
                diagnostic_event: None,
            };
        }
        _ => {}
    }

    // Dispatched delivery failure updates Active-Key queue streak independently
    // of Provider health (fourth consecutive failure triggers hold/tail + session invalidation).
    next_queue.consecutive_failures = next_queue.consecutive_failures.saturating_add(1);
    if next_queue.consecutive_failures >= input.policy.active_key_failure_streak_threshold {
        next_queue.held = true;
        next_queue.moved_to_tail = true;
        next_queue.session_preferences_invalidated = true;
    }

    // Final or sole eligible candidate failure remains Provider-health neutral.
    if input.is_final_or_sole_candidate && !input.has_untried_normal_successor {
        return IdentityPolicyDecision {
            next_health: input.current_health.clone(),
            next_queue,
            candidate_action: CandidateAction::ExhaustedTerminateTransport,
            diagnostic_event: Some(PolicyDiagnosticEvent::FinalCandidateHealthNeutral),
        };
    }

    let mut diagnostic_event = None;
    match *input.outcome {
        TypedAttemptOutcome::Http429 => {
            let prev_score = next_health.score_milli;
            next_health.score_milli = clamp_score(
                i32::from(prev_score) + input.policy.rate_limit_429_score_delta_milli,
                input.policy.score_clamp_milli,
            );
            if next_health.rate_limit_first_at_ms.is_none() {
                next_health.rate_limit_first_at_ms = Some(input.now_ms);
            }
            next_health.recoverable_5xx_streak = 0;
            next_health.auth_quota_streak = 0;
            let cooldown_ms = input
                .policy
                .rate_limit_default_cooldown_ms
                .min(input.policy.rate_limit_cooldown_cap_ms);
            let until_ms = input.now_ms.saturating_add(cooldown_ms);
            next_health.cooldown_until_ms = Some(until_ms);
            next_health.cooldown_kind = Some(CooldownKind::RateLimit429);
            diagnostic_event = Some(PolicyDiagnosticEvent::CooldownEntered {
                kind: CooldownKind::RateLimit429,
                until_ms,
            });
        }
        TypedAttemptOutcome::Http5xx { .. } => {
            next_health.recoverable_5xx_streak =
                next_health.recoverable_5xx_streak.saturating_add(1);
            next_health.auth_quota_streak = 0;
            if next_health.recoverable_5xx_streak >= input.policy.recoverable_5xx_streak_threshold {
                let until_ms = input
                    .now_ms
                    .saturating_add(input.policy.recoverable_5xx_cooldown_ms);
                next_health.cooldown_until_ms = Some(until_ms);
                next_health.cooldown_kind = Some(CooldownKind::Recoverable5xx);
                diagnostic_event = Some(PolicyDiagnosticEvent::CooldownEntered {
                    kind: CooldownKind::Recoverable5xx,
                    until_ms,
                });
            }
        }
        TypedAttemptOutcome::AuthQuota { .. } => {
            next_health.auth_quota_streak = next_health.auth_quota_streak.saturating_add(1);
            next_health.recoverable_5xx_streak = 0;
            if next_health.auth_quota_streak >= input.policy.auth_quota_401_402_403_streak_threshold
            {
                let until_ms = input
                    .now_ms
                    .saturating_add(input.policy.auth_quota_cooldown_ms);
                next_health.cooldown_until_ms = Some(until_ms);
                next_health.cooldown_kind = Some(CooldownKind::AuthQuota);
                diagnostic_event = Some(PolicyDiagnosticEvent::CooldownEntered {
                    kind: CooldownKind::AuthQuota,
                    until_ms,
                });
            }
        }
        TypedAttemptOutcome::TimeoutOrTransport => {
            // Provider timeout/transport errors switch directly without 1h cooldown.
        }
        TypedAttemptOutcome::Success | TypedAttemptOutcome::LocalPreSendOrClientCancel => {}
    }

    if diagnostic_event.is_none() && next_queue.session_preferences_invalidated {
        diagnostic_event = Some(PolicyDiagnosticEvent::ActiveKeyQueueTransition {
            streak: next_queue.consecutive_failures,
        });
    }

    let candidate_action = if input.is_final_or_sole_candidate {
        CandidateAction::ExhaustedTerminateTransport
    } else if input.same_session_consecutive_error {
        CandidateAction::Delay2sThenSwitch
    } else {
        CandidateAction::SwitchNext
    };

    IdentityPolicyDecision {
        next_health,
        next_queue,
        candidate_action,
        diagnostic_event,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn p5_ws3_recovery_actions_preserve_optional_parameter_path() {
        let action = V3AttemptRecoveryAction::StripUnsupportedOptionalParameter {
            path: "reasoning.effort".to_string(),
        };
        assert_eq!(action.clone(), action);
        assert_ne!(action, V3AttemptRecoveryAction::RefreshOAuth);
        assert_ne!(
            V3AttemptRecoveryAction::None,
            V3AttemptRecoveryAction::RefreshOAuth
        );
    }

    #[test]
    fn policy_defaults_satisfy_contract_invariants() {
        let policy = CompiledHealthAndQueuePolicy::default();
        assert!(policy.validate().is_ok());
        assert!(policy.rate_limit_429_score_delta_milli <= -30);
        assert!(policy.rate_limit_cooldown_cap_ms <= 60_000);
        assert_eq!(policy.recoverable_5xx_streak_threshold, 10);
        assert_eq!(policy.auth_quota_401_402_403_streak_threshold, 5);
        assert_eq!(policy.active_key_failure_streak_threshold, 4);
        assert_eq!(policy.remote_sse_first_frame_max_ms, 120_000);
    }

    #[test]
    fn http_429_degrades_score_and_enters_short_cooldown() {
        let policy = CompiledHealthAndQueuePolicy::default();
        let health = IdentityHealthState::default();
        let queue = ActiveKeyQueueState::default();
        let decision = evaluate_identity_policy(IdentityPolicyInput {
            now_ms: 1_000,
            is_final_or_sole_candidate: false,
            has_untried_normal_successor: true,
            same_session_consecutive_error: false,
            current_health: &health,
            current_queue: &queue,
            outcome: &TypedAttemptOutcome::Http429,
            policy: &policy,
        });
        assert_eq!(decision.candidate_action, CandidateAction::SwitchNext);
        assert_eq!(decision.next_health.score_milli, 70);
        assert_eq!(decision.next_health.cooldown_until_ms, Some(16_000));
        assert_eq!(
            decision.next_health.cooldown_kind,
            Some(CooldownKind::RateLimit429)
        );
    }

    #[test]
    fn auth_and_5xx_streaks_enter_one_hour_cooldown_at_declared_thresholds() {
        let policy = CompiledHealthAndQueuePolicy::default();
        let mut health = IdentityHealthState::default();
        let mut queue = ActiveKeyQueueState::default();

        for i in 1..=5 {
            let decision = evaluate_identity_policy(IdentityPolicyInput {
                now_ms: i * 1_000,
                is_final_or_sole_candidate: false,
                has_untried_normal_successor: true,
                same_session_consecutive_error: false,
                current_health: &health,
                current_queue: &queue,
                outcome: &TypedAttemptOutcome::AuthQuota { status: 401 },
                policy: &policy,
            });
            health = decision.next_health;
            queue = decision.next_queue;
            if i < 5 {
                assert!(health.cooldown_until_ms.is_none());
            } else {
                assert_eq!(health.cooldown_until_ms, Some(5_000 + 3_600_000));
                assert_eq!(health.cooldown_kind, Some(CooldownKind::AuthQuota));
            }
            if i == 4 {
                assert!(queue.held && queue.moved_to_tail && queue.session_preferences_invalidated);
            }
        }
    }

    #[test]
    fn final_candidate_failure_remains_health_neutral_and_terminates_transport() {
        let policy = CompiledHealthAndQueuePolicy::default();
        let health = IdentityHealthState::default();
        let queue = ActiveKeyQueueState::default();
        let decision = evaluate_identity_policy(IdentityPolicyInput {
            now_ms: 1_000,
            is_final_or_sole_candidate: true,
            has_untried_normal_successor: false,
            same_session_consecutive_error: true,
            current_health: &health,
            current_queue: &queue,
            outcome: &TypedAttemptOutcome::Http429,
            policy: &policy,
        });
        assert_eq!(
            decision.candidate_action,
            CandidateAction::ExhaustedTerminateTransport
        );
        assert_eq!(decision.next_health, health);
        assert_eq!(
            decision.diagnostic_event,
            Some(PolicyDiagnosticEvent::FinalCandidateHealthNeutral)
        );
    }

    #[test]
    fn success_recovers_score_and_clears_cooldown_and_queue_state() {
        let policy = CompiledHealthAndQueuePolicy::default();
        let health = IdentityHealthState {
            score_milli: 70,
            rate_limit_first_at_ms: Some(1_000),
            recoverable_5xx_streak: 3,
            auth_quota_streak: 2,
            cooldown_until_ms: Some(16_000),
            cooldown_kind: Some(CooldownKind::RateLimit429),
        };
        let queue = ActiveKeyQueueState {
            consecutive_failures: 4,
            held: true,
            moved_to_tail: true,
            session_preferences_invalidated: true,
        };
        let decision = evaluate_identity_policy(IdentityPolicyInput {
            now_ms: 20_000,
            is_final_or_sole_candidate: false,
            has_untried_normal_successor: true,
            same_session_consecutive_error: false,
            current_health: &health,
            current_queue: &queue,
            outcome: &TypedAttemptOutcome::Success,
            policy: &policy,
        });
        assert_eq!(decision.candidate_action, CandidateAction::Accept);
        assert_eq!(decision.next_health.score_milli, 95);
        assert!(decision.next_health.cooldown_until_ms.is_none());
        assert_eq!(decision.next_queue, ActiveKeyQueueState::default());
        assert_eq!(
            decision.diagnostic_event,
            Some(PolicyDiagnosticEvent::CooldownCleared)
        );
    }
}
