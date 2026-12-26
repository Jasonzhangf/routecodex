// @chip:circuit-pure
//! Pure zero-branch attempt-recovery policy circuit (`v3.runtime.attempt_recovery_policy`)
//! composing shared `L0` chip `routecodex.v3.l0.match_ordered_rule`.

use appsdk_chip_compiler::compile_chips;
use pipeline_runtime::ontology::{Chip, CompositeChip, Effect, StaticChain};
use pipeline_runtime::operators::{cmp, logic, lut, mux};
use routecodex_v3_config::table_fsm::l0_chips::{
    l0_match_ordered_rule, V3L0MatchedRulePort, V3L0OrderedRulePolicy,
};
use routecodex_v3_config::table_fsm::{decide_one, select};

#[allow(clippy::enum_variant_names)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum AttemptRecoveryBudgetState {
    #[default]
    RecoveryBudgetFresh,
    RecoveryBudgetCompatUsed,
    RecoveryBudgetOAuthUsed,
    RecoveryBudgetExhausted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum AttemptRecoveryBudgetOp {
    UseCompatReplay,
    UseOAuthReplay,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct AttemptRecoveryBudgetTransition {
    pub(super) from: AttemptRecoveryBudgetState,
    pub(super) op: AttemptRecoveryBudgetOp,
    #[allow(dead_code)]
    pub(super) guard: &'static str,
    pub(super) to: AttemptRecoveryBudgetState,
    #[allow(dead_code)]
    pub(super) emit: &'static str,
}

// @table:transitions object=AttemptRecoveryBudget module=runtime initial=RecoveryBudgetFresh terminal=RecoveryBudgetExhausted
pub(super) const ATTEMPT_RECOVERY_BUDGET_TRANSITIONS: &[AttemptRecoveryBudgetTransition] = &[
    AttemptRecoveryBudgetTransition {
        from: AttemptRecoveryBudgetState::RecoveryBudgetFresh,
        op: AttemptRecoveryBudgetOp::UseCompatReplay,
        guard: "fresh_or_oauth_used",
        to: AttemptRecoveryBudgetState::RecoveryBudgetCompatUsed,
        emit: "attempt_recovery.compat_used",
    },
    AttemptRecoveryBudgetTransition {
        from: AttemptRecoveryBudgetState::RecoveryBudgetOAuthUsed,
        op: AttemptRecoveryBudgetOp::UseCompatReplay,
        guard: "fresh_or_oauth_used",
        to: AttemptRecoveryBudgetState::RecoveryBudgetExhausted,
        emit: "attempt_recovery.exhausted",
    },
    AttemptRecoveryBudgetTransition {
        from: AttemptRecoveryBudgetState::RecoveryBudgetFresh,
        op: AttemptRecoveryBudgetOp::UseOAuthReplay,
        guard: "fresh_or_compat_used",
        to: AttemptRecoveryBudgetState::RecoveryBudgetOAuthUsed,
        emit: "attempt_recovery.oauth_used",
    },
    AttemptRecoveryBudgetTransition {
        from: AttemptRecoveryBudgetState::RecoveryBudgetCompatUsed,
        op: AttemptRecoveryBudgetOp::UseOAuthReplay,
        guard: "fresh_or_compat_used",
        to: AttemptRecoveryBudgetState::RecoveryBudgetExhausted,
        emit: "attempt_recovery.exhausted",
    },
];

// @table:decisions object=AttemptRecoveryBudgetDenyReason module=attempt-recovery
const BUDGET_OP_DENY_REASONS: &[(AttemptRecoveryBudgetOp, &str)] = &[
    (
        AttemptRecoveryBudgetOp::UseCompatReplay,
        "compat replay already used in this episode",
    ),
    (
        AttemptRecoveryBudgetOp::UseOAuthReplay,
        "oauth replay already used in this episode",
    ),
];

pub(super) fn evaluate_attempt_recovery_budget_transition(
    state: AttemptRecoveryBudgetState,
    op: AttemptRecoveryBudgetOp,
) -> Result<AttemptRecoveryBudgetState, String> {
    decide_one(
        ATTEMPT_RECOVERY_BUDGET_TRANSITIONS,
        |row| logic::and(cmp::eq(row.from, state), cmp::eq(row.op, op)),
        |row| row.to,
    )
    .map_err(|_| {
        mux::mux2_lazy(
            cmp::eq(state, AttemptRecoveryBudgetState::RecoveryBudgetExhausted),
            op,
            |_| "attempt recovery replay budget exhausted".to_string(),
            |op| {
                select(BUDGET_OP_DENY_REASONS, |(k, _)| cmp::eq(*k, op))
                    .map_or("attempt recovery replay budget exhausted", |(_, msg)| *msg)
                    .to_string()
            },
        )
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum AttemptRecoveryStatusClass {
    UnsupportedParameterCandidate,
    Unauthorized,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum AttemptRecoveryDecisionOp {
    None,
    StripUnsupportedOptionalParameter,
    RefreshOAuth,
}

#[derive(Debug, Clone, Copy)]
#[allow(dead_code)]
pub(super) struct AttemptRecoveryActionRule {
    pub(super) state: &'static str,
    pub(super) fact: &'static str,
    pub(super) op: &'static str,
    pub(super) complete: Option<bool>,
    pub(super) status_class: Option<AttemptRecoveryStatusClass>,
    pub(super) has_unsupported_path: Option<bool>,
    pub(super) oauth: Option<bool>,
    pub(super) budget_op: Option<AttemptRecoveryBudgetOp>,
    pub(super) decision_op: AttemptRecoveryDecisionOp,
}

// @table:decisions object=AttemptRecoveryAction module=failure-policy
pub(super) const ATTEMPT_RECOVERY_ACTION_RULES: &[AttemptRecoveryActionRule] = &[
    AttemptRecoveryActionRule {
        state: "Incomplete",
        fact: "incomplete_response",
        op: "None",
        complete: Some(false),
        status_class: None,
        has_unsupported_path: None,
        oauth: None,
        budget_op: None,
        decision_op: AttemptRecoveryDecisionOp::None,
    },
    AttemptRecoveryActionRule {
        state: "Complete",
        fact: "http_400_or_422_unsupported_param",
        op: "StripUnsupportedOptionalParameter",
        complete: Some(true),
        status_class: Some(AttemptRecoveryStatusClass::UnsupportedParameterCandidate),
        has_unsupported_path: Some(true),
        oauth: None,
        budget_op: Some(AttemptRecoveryBudgetOp::UseCompatReplay),
        decision_op: AttemptRecoveryDecisionOp::StripUnsupportedOptionalParameter,
    },
    AttemptRecoveryActionRule {
        state: "Complete",
        fact: "http_400_or_422_no_unsupported_param",
        op: "None",
        complete: Some(true),
        status_class: Some(AttemptRecoveryStatusClass::UnsupportedParameterCandidate),
        has_unsupported_path: Some(false),
        oauth: None,
        budget_op: None,
        decision_op: AttemptRecoveryDecisionOp::None,
    },
    AttemptRecoveryActionRule {
        state: "Complete",
        fact: "http_401_oauth",
        op: "RefreshOAuth",
        complete: Some(true),
        status_class: Some(AttemptRecoveryStatusClass::Unauthorized),
        has_unsupported_path: None,
        oauth: Some(true),
        budget_op: Some(AttemptRecoveryBudgetOp::UseOAuthReplay),
        decision_op: AttemptRecoveryDecisionOp::RefreshOAuth,
    },
    AttemptRecoveryActionRule {
        state: "Complete",
        fact: "http_401_non_oauth",
        op: "None",
        complete: Some(true),
        status_class: Some(AttemptRecoveryStatusClass::Unauthorized),
        has_unsupported_path: None,
        oauth: Some(false),
        budget_op: None,
        decision_op: AttemptRecoveryDecisionOp::None,
    },
    AttemptRecoveryActionRule {
        state: "Complete",
        fact: "other_status",
        op: "None",
        complete: Some(true),
        status_class: Some(AttemptRecoveryStatusClass::Other),
        has_unsupported_path: None,
        oauth: None,
        budget_op: None,
        decision_op: AttemptRecoveryDecisionOp::None,
    },
];

// @table:decisions object=AttemptRecoveryStatusClass module=attempt-recovery
#[rustfmt::skip]
const ATTEMPT_RECOVERY_STATUS_CLASS_TABLE: &[(u16, AttemptRecoveryStatusClass)] = &[
    (400, AttemptRecoveryStatusClass::UnsupportedParameterCandidate),
    (422, AttemptRecoveryStatusClass::UnsupportedParameterCandidate),
    (401, AttemptRecoveryStatusClass::Unauthorized),
];

pub(super) fn attempt_recovery_status_class(status: u16) -> AttemptRecoveryStatusClass {
    select(ATTEMPT_RECOVERY_STATUS_CLASS_TABLE, |row| {
        cmp::eq(row.0, status)
    })
    .map_or(AttemptRecoveryStatusClass::Other, |row| row.1)
}

#[derive(Debug, Clone, Copy)]
pub(super) struct V3AttemptRecoveryColdPolicy {
    pub(super) rules: &'static [AttemptRecoveryActionRule],
}

pub(super) const DEFAULT_ATTEMPT_RECOVERY_COLD_POLICY: V3AttemptRecoveryColdPolicy =
    V3AttemptRecoveryColdPolicy {
        rules: ATTEMPT_RECOVERY_ACTION_RULES,
    };

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct V3AttemptRecoveryHotInput {
    pub(super) budget: AttemptRecoveryBudgetState,
    pub(super) complete: bool,
    pub(super) status_class: AttemptRecoveryStatusClass,
    pub(super) has_unsupported_path: bool,
    pub(super) oauth: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct V3AttemptRecoveryPlan {
    pub(super) next_budget: AttemptRecoveryBudgetState,
    pub(super) decision_op: AttemptRecoveryDecisionOp,
}

type V3AttemptRecoveryMatchedPort =
    V3L0MatchedRulePort<V3AttemptRecoveryHotInput, AttemptRecoveryActionRule>;

const _: () = assert!(std::mem::size_of::<V3AttemptRecoveryHotInput>() <= 128);
const _: () = assert!(std::mem::size_of::<V3AttemptRecoveryMatchedPort>() <= 128);
const _: () = assert!(std::mem::size_of::<V3AttemptRecoveryPlan>() <= 128);

pub(super) fn rule_matches_recovery_hot(
    row: &AttemptRecoveryActionRule,
    hot: &V3AttemptRecoveryHotInput,
) -> bool {
    logic::all(&[
        lut::cell_eq(row.complete, hot.complete),
        lut::cell_eq(row.status_class, hot.status_class),
        lut::cell_eq(row.has_unsupported_path, hot.has_unsupported_path),
        lut::cell_eq(row.oauth, hot.oauth),
    ])
}

impl V3L0OrderedRulePolicy<V3AttemptRecoveryHotInput, AttemptRecoveryActionRule>
    for V3AttemptRecoveryColdPolicy
{
    fn ordered_rules(&self) -> &'static [AttemptRecoveryActionRule] {
        self.rules
    }

    fn rule_accepts(
        &self,
        row: &AttemptRecoveryActionRule,
        hot: &V3AttemptRecoveryHotInput,
    ) -> bool {
        rule_matches_recovery_hot(row, hot)
    }

    fn no_match_error(&self) -> &'static str {
        "attempt recovery action decision table must resolve uniquely"
    }
}

fn chip_settle_recovery_budget(
    _cold: &V3AttemptRecoveryColdPolicy,
    matched: V3AttemptRecoveryMatchedPort,
) -> Result<V3AttemptRecoveryPlan, String> {
    let budget = matched.hot.budget;
    let rule = matched.rule;
    let plan = mux::mux_opt_lazy(
        rule.budget_op,
        |op| {
            mux::mux_result_lazy(
                evaluate_attempt_recovery_budget_transition(budget, op),
                |next| V3AttemptRecoveryPlan {
                    next_budget: next,
                    decision_op: rule.decision_op,
                },
                |_| V3AttemptRecoveryPlan {
                    next_budget: budget,
                    decision_op: AttemptRecoveryDecisionOp::None,
                },
            )
        },
        || V3AttemptRecoveryPlan {
            next_budget: budget,
            decision_op: rule.decision_op,
        },
    );
    Ok(plan)
}

#[compile_chips(typed)]
pub(super) fn v3_runtime_attempt_recovery_policy_circuit(
) -> impl CompositeChip<V3AttemptRecoveryColdPolicy, V3AttemptRecoveryHotInput, V3AttemptRecoveryPlan>
{
    StaticChain::bind_chips(
        "v3.runtime.attempt_recovery_policy",
        "attempt-recovery-facts",
        "attempt-recovery-plan",
        [
            Chip::new(
                "routecodex.v3.l0.match_ordered_rule",
                "attempt-recovery-facts",
                "attempt-recovery-matched-rule",
                Effect::Pure,
                l0_match_ordered_rule,
            ),
            Chip::new(
                "settle_recovery_budget",
                "attempt-recovery-matched-rule",
                "attempt-recovery-plan",
                Effect::Pure,
                chip_settle_recovery_budget,
            ),
        ],
    )
}
