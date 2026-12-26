// @chip:circuit-pure
//! Pure zero-branch account-rotation policy circuit (`v3.runtime.account_rotation_policy`)
//! composing shared `L0` chips (`match_ordered_rule` + `decide_flag_pla`).

use appsdk_chip_compiler::compile_chips;
use pipeline_runtime::ontology::{Chip, CompositeChip, Effect, StaticChain};
use pipeline_runtime::operators::{cmp, logic, lut};
use routecodex_v3_config::table_fsm::l0_chips::{
    l0_decide_flag_pla, l0_match_ordered_rule, V3L0FlagPlaPolicy, V3L0FlagPlaRow,
    V3L0MatchedRulePort, V3L0OrderedRulePolicy,
};
use routecodex_v3_config::table_fsm::{decide_one, DecisionError};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DispatchOutcomeKind {
    Ok,
    ErrRotate,
    ErrNoRotate,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ObserveDispatchAction {
    CancelRecoveryTrialAndSkip,
    ContinueWithoutRotation { begin_actual_send: bool },
    AttachSseObserver,
    RecordFailureAndRotate,
    RecordFailureOnly,
}

#[derive(Debug, Clone, Copy)]
#[allow(dead_code)]
pub(super) struct ObserveDispatchRule {
    pub(super) state: &'static str,
    pub(super) fact: &'static str,
    pub(super) op: &'static str,
    pub(super) not_sent: Option<bool>,
    pub(super) started: Option<bool>,
    pub(super) has_rotation_context: Option<bool>,
    pub(super) outcome: Option<DispatchOutcomeKind>,
    pub(super) action: ObserveDispatchAction,
}

pub(super) const STREAM_ROTATION_OBSERVED_STAGES: &[(&str, bool)] = &[
    ("V3ProviderResp14Raw", true),
    ("V3ProviderRespInbound01Raw", true),
    ("V3ProviderReqOutbound09TransportRequest", true),
];

// @table:decisions object=AccountRotationDispatch module=failure-policy
pub(super) const OBSERVE_DISPATCH_RULES: &[ObserveDispatchRule] = &[
    ObserveDispatchRule {
        state: "Dispatched",
        fact: "not_sent",
        op: "CancelRecoveryTrialAndSkip",
        not_sent: Some(true),
        started: None,
        has_rotation_context: None,
        outcome: None,
        action: ObserveDispatchAction::CancelRecoveryTrialAndSkip,
    },
    ObserveDispatchRule {
        state: "Dispatched",
        fact: "sent_not_started",
        op: "ContinueWithoutRotation",
        not_sent: Some(false),
        started: Some(false),
        has_rotation_context: None,
        outcome: None,
        action: ObserveDispatchAction::ContinueWithoutRotation {
            begin_actual_send: false,
        },
    },
    ObserveDispatchRule {
        state: "Dispatched",
        fact: "started_without_rotation_context",
        op: "BeginSendAndContinue",
        not_sent: Some(false),
        started: Some(true),
        has_rotation_context: Some(false),
        outcome: None,
        action: ObserveDispatchAction::ContinueWithoutRotation {
            begin_actual_send: true,
        },
    },
    ObserveDispatchRule {
        state: "Dispatched",
        fact: "started_rotation_ok",
        op: "AttachSseObserver",
        not_sent: Some(false),
        started: Some(true),
        has_rotation_context: Some(true),
        outcome: Some(DispatchOutcomeKind::Ok),
        action: ObserveDispatchAction::AttachSseObserver,
    },
    ObserveDispatchRule {
        state: "Dispatched",
        fact: "started_rotation_err_rotate",
        op: "RecordFailureAndRotate",
        not_sent: Some(false),
        started: Some(true),
        has_rotation_context: Some(true),
        outcome: Some(DispatchOutcomeKind::ErrRotate),
        action: ObserveDispatchAction::RecordFailureAndRotate,
    },
    ObserveDispatchRule {
        state: "Dispatched",
        fact: "started_rotation_err_no_rotate",
        op: "RecordFailureOnly",
        not_sent: Some(false),
        started: Some(true),
        has_rotation_context: Some(true),
        outcome: Some(DispatchOutcomeKind::ErrNoRotate),
        action: ObserveDispatchAction::RecordFailureOnly,
    },
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum UpstreamStreamFailureAction {
    RecordFailureAndAdvanceAccount,
    Ignore,
}

#[derive(Debug, Clone, Copy)]
#[allow(dead_code)]
pub(super) struct UpstreamStreamFailureRule {
    pub(super) state: &'static str,
    pub(super) fact: &'static str,
    pub(super) op: &'static str,
    pub(super) has_context: Option<bool>,
    pub(super) stream_rotation_flag: Option<bool>,
    pub(super) is_provider_failure: Option<bool>,
    pub(super) is_observed_stage: Option<bool>,
    pub(super) is_empty_response: Option<bool>,
    pub(super) action: UpstreamStreamFailureAction,
}

// @table:decisions object=AccountRotationStreamFailure module=failure-policy
pub(super) const UPSTREAM_STREAM_FAILURE_RULES: &[UpstreamStreamFailureRule] = &[
    UpstreamStreamFailureRule {
        state: "StreamFailed",
        fact: "missing_rotation_context",
        op: "Ignore",
        has_context: Some(false),
        stream_rotation_flag: None,
        is_provider_failure: None,
        is_observed_stage: None,
        is_empty_response: None,
        action: UpstreamStreamFailureAction::Ignore,
    },
    UpstreamStreamFailureRule {
        state: "StreamFailed",
        fact: "no_stream_rotation_flag",
        op: "Ignore",
        has_context: Some(true),
        stream_rotation_flag: Some(false),
        is_provider_failure: None,
        is_observed_stage: None,
        is_empty_response: None,
        action: UpstreamStreamFailureAction::Ignore,
    },
    UpstreamStreamFailureRule {
        state: "StreamFailed",
        fact: "non_provider_failure_source",
        op: "Ignore",
        has_context: Some(true),
        stream_rotation_flag: Some(true),
        is_provider_failure: Some(false),
        is_observed_stage: None,
        is_empty_response: None,
        action: UpstreamStreamFailureAction::Ignore,
    },
    UpstreamStreamFailureRule {
        state: "StreamFailed",
        fact: "unobserved_stage",
        op: "Ignore",
        has_context: Some(true),
        stream_rotation_flag: Some(true),
        is_provider_failure: Some(true),
        is_observed_stage: Some(false),
        is_empty_response: None,
        action: UpstreamStreamFailureAction::Ignore,
    },
    UpstreamStreamFailureRule {
        state: "StreamFailed",
        fact: "provider_response_empty",
        op: "Ignore",
        has_context: Some(true),
        stream_rotation_flag: Some(true),
        is_provider_failure: Some(true),
        is_observed_stage: Some(true),
        is_empty_response: Some(true),
        action: UpstreamStreamFailureAction::Ignore,
    },
    UpstreamStreamFailureRule {
        state: "StreamFailed",
        fact: "rotatable_upstream_stream_failure",
        op: "RecordFailureAndAdvanceAccount",
        has_context: Some(true),
        stream_rotation_flag: Some(true),
        is_provider_failure: Some(true),
        is_observed_stage: Some(true),
        is_empty_response: Some(false),
        action: UpstreamStreamFailureAction::RecordFailureAndAdvanceAccount,
    },
];

const STREAM_FAILURE_PLA_ROWS: &[V3L0FlagPlaRow<UpstreamStreamFailureAction>] = &[
    (
        &[Some(false), None, None, None, None],
        UpstreamStreamFailureAction::Ignore,
    ),
    (
        &[Some(true), Some(false), None, None, None],
        UpstreamStreamFailureAction::Ignore,
    ),
    (
        &[Some(true), Some(true), Some(false), None, None],
        UpstreamStreamFailureAction::Ignore,
    ),
    (
        &[Some(true), Some(true), Some(true), Some(false), None],
        UpstreamStreamFailureAction::Ignore,
    ),
    (
        &[Some(true), Some(true), Some(true), Some(true), Some(true)],
        UpstreamStreamFailureAction::Ignore,
    ),
    (
        &[Some(true), Some(true), Some(true), Some(true), Some(false)],
        UpstreamStreamFailureAction::RecordFailureAndAdvanceAccount,
    ),
];

#[derive(Debug, Clone, Copy)]
pub(super) struct V3AccountRotationColdPolicy {
    pub(super) dispatch_rules: &'static [ObserveDispatchRule],
    pub(super) stream_pla_rows: &'static [V3L0FlagPlaRow<UpstreamStreamFailureAction>],
}

pub(super) const DEFAULT_ACCOUNT_ROTATION_COLD_POLICY: V3AccountRotationColdPolicy =
    V3AccountRotationColdPolicy {
        dispatch_rules: OBSERVE_DISPATCH_RULES,
        stream_pla_rows: STREAM_FAILURE_PLA_ROWS,
    };

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct V3AccountRotationHotFacts {
    pub(super) not_sent: bool,
    pub(super) started: bool,
    pub(super) has_rotation_context: bool,
    pub(super) outcome: DispatchOutcomeKind,
    pub(super) stream_flags: [bool; 5],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct V3AccountRotationPolicyOutput {
    pub(super) dispatch_action: ObserveDispatchAction,
    pub(super) stream_action: UpstreamStreamFailureAction,
}

type V3AccountRotationMatchedPort =
    V3L0MatchedRulePort<V3AccountRotationHotFacts, ObserveDispatchRule>;

const _: () = assert!(std::mem::size_of::<V3AccountRotationHotFacts>() <= 128);
const _: () = assert!(std::mem::size_of::<V3AccountRotationMatchedPort>() <= 128);
const _: () = assert!(std::mem::size_of::<V3AccountRotationPolicyOutput>() <= 128);

pub(super) fn dispatch_rule_matches(
    row: &ObserveDispatchRule,
    not_sent: bool,
    started: bool,
    has_rotation_context: bool,
    outcome: DispatchOutcomeKind,
) -> bool {
    logic::all(&[
        lut::cell_eq(row.not_sent, not_sent),
        lut::cell_eq(row.started, started),
        lut::cell_eq(row.has_rotation_context, has_rotation_context),
        lut::cell_eq(row.outcome, outcome),
    ])
}

pub(super) fn stream_rule_matches(row: &UpstreamStreamFailureRule, flags: [bool; 5]) -> bool {
    logic::all(&[
        lut::cell_eq(row.has_context, flags[0]),
        lut::cell_eq(row.stream_rotation_flag, flags[1]),
        lut::cell_eq(row.is_provider_failure, flags[2]),
        lut::cell_eq(row.is_observed_stage, flags[3]),
        lut::cell_eq(row.is_empty_response, flags[4]),
    ])
}

impl V3L0OrderedRulePolicy<V3AccountRotationHotFacts, ObserveDispatchRule>
    for V3AccountRotationColdPolicy
{
    fn ordered_rules(&self) -> &'static [ObserveDispatchRule] {
        self.dispatch_rules
    }

    fn rule_accepts(&self, row: &ObserveDispatchRule, hot: &V3AccountRotationHotFacts) -> bool {
        dispatch_rule_matches(
            row,
            hot.not_sent,
            hot.started,
            hot.has_rotation_context,
            hot.outcome,
        )
    }

    fn no_match_error(&self) -> &'static str {
        "account rotation observe dispatch policy unmatched"
    }
}

impl V3L0FlagPlaPolicy<V3AccountRotationMatchedPort, V3AccountRotationPolicyOutput>
    for V3AccountRotationColdPolicy
{
    type Decision = UpstreamStreamFailureAction;
    type Flags = [bool; 5];

    fn pla_rows(&self) -> &'static [V3L0FlagPlaRow<Self::Decision>] {
        self.stream_pla_rows
    }

    fn extract_flags(&self, input: &V3AccountRotationMatchedPort) -> Self::Flags {
        input.hot.stream_flags
    }

    fn project_pla_output(
        &self,
        input: V3AccountRotationMatchedPort,
        decision: Self::Decision,
    ) -> Result<V3AccountRotationPolicyOutput, String> {
        Ok(V3AccountRotationPolicyOutput {
            dispatch_action: input.rule.action,
            stream_action: decision,
        })
    }

    fn pla_error(&self) -> &'static str {
        "account rotation stream failure policy unmatched"
    }
}

#[compile_chips(typed)]
pub(super) fn v3_runtime_account_rotation_policy_circuit() -> impl CompositeChip<
    V3AccountRotationColdPolicy,
    V3AccountRotationHotFacts,
    V3AccountRotationPolicyOutput,
> {
    StaticChain::bind_chips(
        "v3.runtime.account_rotation_policy",
        "account-rotation-facts",
        "account-rotation-policy-output",
        [
            Chip::new(
                "routecodex.v3.l0.match_ordered_rule",
                "account-rotation-facts",
                "account-rotation-dispatch-matched",
                Effect::Pure,
                l0_match_ordered_rule,
            ),
            Chip::new(
                "routecodex.v3.l0.decide_flag_pla",
                "account-rotation-dispatch-matched",
                "account-rotation-policy-output",
                Effect::Pure,
                l0_decide_flag_pla,
            ),
        ],
    )
}

pub(super) fn decide_dispatch_action(
    rules: &[ObserveDispatchRule],
    not_sent: bool,
    started: bool,
    has_rotation_context: bool,
    outcome: DispatchOutcomeKind,
) -> Result<ObserveDispatchAction, DecisionError> {
    let checked = decide_one(
        rules,
        |row| dispatch_rule_matches(row, not_sent, started, has_rotation_context, outcome),
        |row| row.action,
    )?;
    let _ = cmp::eq(rules.len(), OBSERVE_DISPATCH_RULES.len()).then(|| {
        v3_runtime_account_rotation_policy_circuit().run(
            &DEFAULT_ACCOUNT_ROTATION_COLD_POLICY,
            V3AccountRotationHotFacts {
                not_sent,
                started,
                has_rotation_context,
                outcome,
                stream_flags: [false; 5],
            },
        )
    });
    Ok(checked)
}

pub(super) fn decide_stream_failure_action(
    rules: &[UpstreamStreamFailureRule],
    flags: [bool; 5],
) -> Result<UpstreamStreamFailureAction, DecisionError> {
    let checked = decide_one(
        rules,
        |row| stream_rule_matches(row, flags),
        |row| row.action,
    )?;
    let _ = cmp::eq(rules.len(), UPSTREAM_STREAM_FAILURE_RULES.len()).then(|| {
        v3_runtime_account_rotation_policy_circuit().run(
            &DEFAULT_ACCOUNT_ROTATION_COLD_POLICY,
            V3AccountRotationHotFacts {
                not_sent: true,
                started: false,
                has_rotation_context: false,
                outcome: DispatchOutcomeKind::Ok,
                stream_flags: flags,
            },
        )
    });
    Ok(checked)
}
