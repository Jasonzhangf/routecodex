// @chip:circuit-pure
//! Pure zero-branch backoff policy circuit (`routecodex.v3.error.backoff_policy`)
//! composing shared `L0` chips (`decide_flag_pla` + `match_ordered_rule`).

use appsdk_chip_compiler::compile_chips;
use pipeline_runtime::ontology::{Chip, CompositeChip, Effect, StaticChain};
use pipeline_runtime::operators::{cmp, logic, mux};
use routecodex_v3_fsm::l0_chips::{
    l0_decide_flag_pla, l0_match_ordered_rule, V3L0FlagPlaPolicy, V3L0FlagPlaRow,
    V3L0MatchedRulePort, V3L0OrderedRulePolicy,
};
use routecodex_v3_fsm::{decide_one, DecisionError};

// @table:decisions object=ConsecutiveErrorBackoff module=error-backoff
pub const CONSECUTIVE_ERROR_BACKOFF_TABLE: &[(u32, Option<u32>, u64)] = &[
    (0, Some(0), 0),
    (1, Some(1), 2_000),
    (2, Some(2), 5_000),
    (3, None, 9_000),
];

// @table:decisions object=LocalOverloadBackoff module=error-backoff
pub const LOCAL_OVERLOAD_BACKOFF_TABLE: &[(u32, Option<u32>, u64)] = &[
    (0, Some(0), 0),
    (1, Some(1), 15_000),
    (2, Some(2), 35_000),
    (3, None, 69_000),
];

fn ordinal_in_band(ordinal: u32, min_ord: u32, max_ord: Option<u32>) -> bool {
    logic::and(
        cmp::ge(ordinal, min_ord),
        max_ord.is_none_or(|max| cmp::le(ordinal, max)),
    )
}

pub fn resolve_consecutive_error_backoff_ms(
    consecutive_error_ordinal: u32,
) -> Result<u64, DecisionError> {
    decide_one(
        CONSECUTIVE_ERROR_BACKOFF_TABLE,
        |&(min_ord, max_ord, _)| ordinal_in_band(consecutive_error_ordinal, min_ord, max_ord),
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

// @table:decisions object=ConsecutiveErrorBackoffEligibility module=error-backoff
const BACKOFF_ELIGIBILITY_PLA: &[V3L0FlagPlaRow<V3ConsecutiveBackoffDecision>] = &[
    (
        &[Some(false), None, None],
        V3ConsecutiveBackoffDecision::SkipPreDispatch,
    ),
    (
        &[Some(true), Some(false), None],
        V3ConsecutiveBackoffDecision::SkipDifferentProvider,
    ),
    (
        &[Some(true), Some(true), Some(false)],
        V3ConsecutiveBackoffDecision::SkipNearResidenceDeadline,
    ),
    (
        &[Some(true), Some(true), Some(true)],
        V3ConsecutiveBackoffDecision::ApplyLadder,
    ),
];

#[derive(Debug, Clone, Copy)]
pub struct V3BackoffColdPolicy {
    pub pla_rows: &'static [V3L0FlagPlaRow<V3ConsecutiveBackoffDecision>],
    pub ladder_rows: &'static [(u32, Option<u32>, u64)],
}

pub const DEFAULT_BACKOFF_COLD_POLICY: V3BackoffColdPolicy = V3BackoffColdPolicy {
    pla_rows: BACKOFF_ELIGIBILITY_PLA,
    ladder_rows: CONSECUTIVE_ERROR_BACKOFF_TABLE,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct V3BackoffPolicyInput {
    pub facts: V3ConsecutiveBackoffFacts,
    pub consecutive_error_ordinal: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct V3BackoffAdjudicatedPort {
    pub decision: V3ConsecutiveBackoffDecision,
    pub effective_ordinal: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct V3BackoffPolicyPlan {
    pub decision: V3ConsecutiveBackoffDecision,
    pub backoff_ms: u64,
}

type V3BackoffLadderMatchedPort =
    V3L0MatchedRulePort<V3BackoffAdjudicatedPort, (u32, Option<u32>, u64)>;

const _: () = assert!(std::mem::size_of::<V3BackoffPolicyInput>() <= 128);
const _: () = assert!(std::mem::size_of::<V3BackoffAdjudicatedPort>() <= 128);
const _: () = assert!(std::mem::size_of::<V3BackoffPolicyPlan>() <= 128);

impl V3L0FlagPlaPolicy<V3BackoffPolicyInput, V3BackoffAdjudicatedPort> for V3BackoffColdPolicy {
    type Decision = V3ConsecutiveBackoffDecision;
    type Flags = [bool; 3];

    fn pla_rows(&self) -> &'static [V3L0FlagPlaRow<Self::Decision>] {
        self.pla_rows
    }

    fn extract_flags(&self, input: &V3BackoffPolicyInput) -> Self::Flags {
        [
            input.facts.attempt_dispatched,
            input.facts.same_provider,
            input.facts.has_budget_for_backoff,
        ]
    }

    fn project_pla_output(
        &self,
        input: V3BackoffPolicyInput,
        decision: Self::Decision,
    ) -> Result<V3BackoffAdjudicatedPort, String> {
        let apply = cmp::eq(decision, V3ConsecutiveBackoffDecision::ApplyLadder);
        Ok(V3BackoffAdjudicatedPort {
            decision,
            effective_ordinal: mux::mux2(apply, input.consecutive_error_ordinal, 0),
        })
    }

    fn pla_error(&self) -> &'static str {
        "consecutive backoff eligibility PLA ambiguous or incomplete"
    }
}

impl V3L0OrderedRulePolicy<V3BackoffAdjudicatedPort, (u32, Option<u32>, u64)>
    for V3BackoffColdPolicy
{
    fn ordered_rules(&self) -> &'static [(u32, Option<u32>, u64)] {
        self.ladder_rows
    }

    fn rule_accepts(&self, rule: &(u32, Option<u32>, u64), hot: &V3BackoffAdjudicatedPort) -> bool {
        ordinal_in_band(hot.effective_ordinal, rule.0, rule.1)
    }

    fn no_match_error(&self) -> &'static str {
        "consecutive backoff ladder table incomplete"
    }
}

fn chip_project_backoff_plan(
    _cold: &V3BackoffColdPolicy,
    matched: V3BackoffLadderMatchedPort,
) -> Result<V3BackoffPolicyPlan, String> {
    Ok(V3BackoffPolicyPlan {
        decision: matched.hot.decision,
        backoff_ms: matched.rule.2,
    })
}

#[compile_chips(typed)]
pub fn v3_error_backoff_policy_circuit(
) -> impl CompositeChip<V3BackoffColdPolicy, V3BackoffPolicyInput, V3BackoffPolicyPlan> {
    StaticChain::bind_chips(
        "routecodex.v3.error.backoff_policy",
        "backoff-policy-input",
        "backoff-policy-plan",
        [
            Chip::new(
                "routecodex.v3.l0.decide_flag_pla",
                "backoff-policy-input",
                "backoff-adjudicated-port",
                Effect::Pure,
                l0_decide_flag_pla,
            ),
            Chip::new(
                "routecodex.v3.l0.match_ordered_rule",
                "backoff-adjudicated-port",
                "backoff-ladder-matched-port",
                Effect::Pure,
                l0_match_ordered_rule,
            ),
            Chip::new(
                "project_backoff_plan",
                "backoff-ladder-matched-port",
                "backoff-policy-plan",
                Effect::Pure,
                chip_project_backoff_plan,
            ),
        ],
    )
}

pub fn resolve_consecutive_error_backoff_decision(
    facts: &V3ConsecutiveBackoffFacts,
) -> Result<V3ConsecutiveBackoffDecision, DecisionError> {
    v3_error_backoff_policy_circuit()
        .run(
            &DEFAULT_BACKOFF_COLD_POLICY,
            V3BackoffPolicyInput {
                facts: *facts,
                consecutive_error_ordinal: 0,
            },
        )
        .map(|plan| plan.decision)
        .map_err(|_| DecisionError::NoMatch)
}

pub fn resolve_local_overload_backoff_ms(
    consecutive_error_ordinal: u32,
    custom_ladder: Option<&[u64]>,
) -> Result<u64, DecisionError> {
    mux::mux2_lazy(
        cmp::eq(consecutive_error_ordinal, 0),
        (),
        |_| Ok(0),
        |_| {
            mux::mux_opt_lazy(
                custom_ladder.filter(|l| logic::not(l.is_empty())),
                |ladder| {
                    let idx = usize::try_from(consecutive_error_ordinal.saturating_sub(1))
                        .unwrap_or(usize::MAX)
                        .min(ladder.len() - 1);
                    Ok(ladder[idx])
                },
                || {
                    decide_one(
                        LOCAL_OVERLOAD_BACKOFF_TABLE,
                        |&(min_ord, max_ord, _)| {
                            ordinal_in_band(consecutive_error_ordinal, min_ord, max_ord)
                        },
                        |&(_, _, backoff_ms)| backoff_ms,
                    )
                },
            )
        },
    )
}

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

pub fn is_retryable_local_overload_status(status: Option<u16>) -> bool {
    decide_one(
        LOCAL_OVERLOAD_RETRYABLE_STATUS_TABLE,
        |&(entry_status, _)| cmp::eq(entry_status, status),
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

pub type V3LocalOverloadRetryRuleRow = (bool, V3LocalOverloadRetryDecision);

// @table:decisions object=LocalOverloadRetryDecision module=error-backoff
pub const LOCAL_OVERLOAD_RETRY_DECISION_TABLE: &[V3LocalOverloadRetryRuleRow] = &[
    (true, V3LocalOverloadRetryDecision::RetryWithBackoff),
    (false, V3LocalOverloadRetryDecision::PreserveTerminal),
];

pub fn resolve_local_overload_retry(
    facts: &V3LocalOverloadRetryFacts,
) -> Result<V3LocalOverloadRetryDecision, DecisionError> {
    let retry_eligible = logic::all(&[
        facts.is_local,
        facts.wait_until_slot,
        facts.is_terminal_exhaustion,
        facts.is_retryable_source,
        is_retryable_local_overload_status(facts.status),
    ]);
    decide_one(
        LOCAL_OVERLOAD_RETRY_DECISION_TABLE,
        |&(matches, _)| cmp::eq(matches, retry_eligible),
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
                same_provider: true,
                has_budget_for_backoff: false,
            })
            .unwrap(),
            V3ConsecutiveBackoffDecision::SkipNearResidenceDeadline
        );
        let plan = v3_error_backoff_policy_circuit()
            .run(
                &DEFAULT_BACKOFF_COLD_POLICY,
                V3BackoffPolicyInput {
                    facts: V3ConsecutiveBackoffFacts {
                        attempt_dispatched: true,
                        same_provider: true,
                        has_budget_for_backoff: true,
                    },
                    consecutive_error_ordinal: 2,
                },
            )
            .unwrap();
        assert_eq!(plan.decision, V3ConsecutiveBackoffDecision::ApplyLadder);
        assert_eq!(plan.backoff_ms, 5_000);
    }

    #[test]
    fn ladders_and_local_overload_retry_preserve_contracts() {
        assert_eq!(resolve_consecutive_error_backoff_ms(0).unwrap(), 0);
        assert_eq!(resolve_consecutive_error_backoff_ms(1).unwrap(), 2_000);
        assert_eq!(resolve_consecutive_error_backoff_ms(2).unwrap(), 5_000);
        assert_eq!(resolve_consecutive_error_backoff_ms(3).unwrap(), 9_000);
        assert_eq!(resolve_local_overload_backoff_ms(0, None).unwrap(), 0);
        assert_eq!(resolve_local_overload_backoff_ms(1, None).unwrap(), 15_000);
        assert_eq!(resolve_local_overload_backoff_ms(2, None).unwrap(), 35_000);
        assert_eq!(resolve_local_overload_backoff_ms(3, None).unwrap(), 69_000);
        let ladder = [50, 100, 150];
        assert_eq!(
            resolve_local_overload_backoff_ms(2, Some(&ladder)).unwrap(),
            100
        );
        assert_eq!(
            resolve_local_overload_backoff_ms(9, Some(&ladder)).unwrap(),
            150
        );
        assert!(is_retryable_local_overload_status(Some(429)));
        assert!(!is_retryable_local_overload_status(Some(400)));
    }
}
