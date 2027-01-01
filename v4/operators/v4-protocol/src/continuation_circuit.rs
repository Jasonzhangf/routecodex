// @chip:circuit-pure
//! SESE 2-chip circuit deciding `previous_response_id` continuation binding and
//! bounded refill admission (`max_refills = 1`).

use pipeline_runtime::ontology::{Chip, CompositeChip, Effect, StaticChain};
use pipeline_runtime::operators::flag_lut::{FlagRow, Tagged, ANY, IS, NOT};
use pipeline_runtime::operators::fsm::TransitionRow;
use pipeline_runtime::operators::{cmp, logic, lut};
use v4_ontology::l0::{
    l0_decide_flag_pla, l0_fsm_transition, V4L0FlagPlaPolicy, V4L0FsmTransitionPolicy,
};
use v4_ontology::sealed::SealedState;
use v4_ontology::states::{
    ResponseDeliveryAction, ResponseDeliveryEvent, ResponseDeliveryState,
    RESPONSE_DELIVERY_TRANSITIONS,
};

/// Input facts fed into `routecodex.v4.protocol.continuation_bind`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ContinuationBindInput {
    pub has_previous_response_id: bool,
    pub found_history: bool,
    pub refill_count: u8,
    pub needs_refill: bool,
}

/// Exhaustive PLA decision over continuation binding and refill budget facts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContinuationBindDecision {
    NoContinuation,
    BindHistory,
    HistoryMiss,
    RefillNow,
    StopBudgetExhausted,
}

/// Outcome emitted by `routecodex.v4.protocol.continuation_bind`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContinuationBindOutcome {
    NoContinuation,
    BindHistory,
    HistoryMiss,
    Refill { next_refill_count: u8 },
    Stop { reason: &'static str },
}

// Fact vector order: [has_previous_response_id, found_history, needs_refill, refill_allowed].
// Covers all 2^4 = 16 combinations with mutually exclusive rows.
// @table:decisions id=v4.decisions.continuation_bind object=ResponseDelivery hit=unique
pub const CONTINUATION_BIND_PLA: &[FlagRow<ContinuationBindDecision, 4>] = &[
    FlagRow {
        when: [ANY, ANY, IS, IS],
        out: ContinuationBindDecision::RefillNow,
    },
    FlagRow {
        when: [ANY, ANY, IS, NOT],
        out: ContinuationBindDecision::StopBudgetExhausted,
    },
    FlagRow {
        when: [NOT, ANY, NOT, ANY],
        out: ContinuationBindDecision::NoContinuation,
    },
    FlagRow {
        when: [IS, IS, NOT, ANY],
        out: ContinuationBindDecision::BindHistory,
    },
    FlagRow {
        when: [IS, NOT, NOT, ANY],
        out: ContinuationBindDecision::HistoryMiss,
    },
];

/// Static KV mapping from `ContinuationBindDecision` to the `ToolHarvested` FSM event.
const CONTINUATION_EVENTS: &[(ContinuationBindDecision, ResponseDeliveryEvent)] = &[
    (
        ContinuationBindDecision::NoContinuation,
        ResponseDeliveryEvent::MarkDeliverable,
    ),
    (
        ContinuationBindDecision::BindHistory,
        ResponseDeliveryEvent::MarkDeliverable,
    ),
    (
        ContinuationBindDecision::HistoryMiss,
        ResponseDeliveryEvent::MarkDeliverable,
    ),
    (
        ContinuationBindDecision::RefillNow,
        ResponseDeliveryEvent::RequestRefill,
    ),
    (
        ContinuationBindDecision::StopBudgetExhausted,
        ResponseDeliveryEvent::EmitEmpty502,
    ),
];

/// Typed cold policy owning `CONTINUATION_BIND_PLA`, FSM transitions, and `max_refills`.
#[derive(Debug, Clone, Copy)]
pub struct V4ContinuationBindColdPolicy {
    pub pla_rows: &'static [FlagRow<ContinuationBindDecision, 4>],
    pub transitions: &'static [TransitionRow<
        ResponseDeliveryState,
        ResponseDeliveryEvent,
        ResponseDeliveryAction,
    >],
    pub max_refills: u8,
}

pub const DEFAULT_CONTINUATION_BIND_POLICY: V4ContinuationBindColdPolicy =
    V4ContinuationBindColdPolicy {
        pla_rows: CONTINUATION_BIND_PLA,
        transitions: RESPONSE_DELIVERY_TRANSITIONS,
        max_refills: 1,
    };

impl V4L0FlagPlaPolicy<4> for V4ContinuationBindColdPolicy {
    type Decision = ContinuationBindDecision;

    fn pla_rows(&self) -> &'static [FlagRow<Self::Decision, 4>] {
        self.pla_rows
    }
}

impl V4L0FsmTransitionPolicy<ResponseDeliveryState, ResponseDeliveryEvent, ResponseDeliveryAction>
    for V4ContinuationBindColdPolicy
{
    fn transitions(
        &self,
    ) -> &'static [TransitionRow<
        ResponseDeliveryState,
        ResponseDeliveryEvent,
        ResponseDeliveryAction,
    >] {
        self.transitions
    }
}

/// Pure predicate checking whether a bounded refill attempt is still permitted.
pub fn should_refill_attempt(
    policy: &V4ContinuationBindColdPolicy,
    refill_count: u8,
    needs_refill: bool,
) -> bool {
    logic::and(needs_refill, cmp::lt(refill_count, policy.max_refills))
}

fn step_decide_continuation(
    cold: &V4ContinuationBindColdPolicy,
    input: ContinuationBindInput,
) -> Result<Tagged<ContinuationBindDecision, ContinuationBindInput>, String> {
    let refill_allowed = cmp::lt(input.refill_count, cold.max_refills);
    let flags = [
        input.has_previous_response_id,
        input.found_history,
        input.needs_refill,
        refill_allowed,
    ];
    l0_decide_flag_pla(
        cold,
        Tagged {
            value: flags,
            payload: input,
        },
    )
}

fn outcome_for_decision(
    decision: ContinuationBindDecision,
    refill_count: u8,
) -> ContinuationBindOutcome {
    let next = refill_count.saturating_add(1);
    let table: &[(ContinuationBindDecision, ContinuationBindOutcome)] = &[
        (
            ContinuationBindDecision::NoContinuation,
            ContinuationBindOutcome::NoContinuation,
        ),
        (
            ContinuationBindDecision::BindHistory,
            ContinuationBindOutcome::BindHistory,
        ),
        (
            ContinuationBindDecision::HistoryMiss,
            ContinuationBindOutcome::HistoryMiss,
        ),
        (
            ContinuationBindDecision::RefillNow,
            ContinuationBindOutcome::Refill {
                next_refill_count: next,
            },
        ),
        (
            ContinuationBindDecision::StopBudgetExhausted,
            ContinuationBindOutcome::Stop {
                reason: "REFILL_BUDGET_EXHAUSTED",
            },
        ),
    ];
    lut::lookup_unique(table, |(d, _)| cmp::eq(*d, decision))
        .map(|(_, o)| *o)
        .unwrap_or(ContinuationBindOutcome::Stop {
            reason: "CONTINUATION_DECISION_MISSING",
        })
}

fn step_advance_continuation(
    cold: &V4ContinuationBindColdPolicy,
    verdict: Tagged<ContinuationBindDecision, ContinuationBindInput>,
) -> Result<ContinuationBindOutcome, String> {
    let (_, event) = lut::lookup_unique(CONTINUATION_EVENTS, |(d, _)| cmp::eq(*d, verdict.value))
        .map_err(str::to_owned)?;
    let s0 = SealedState::<ResponseDeliveryState>::init();
    let (s1, _) = l0_fsm_transition(cold, s0, ResponseDeliveryEvent::ApplyCompat)?;
    let (s2, _) = l0_fsm_transition(cold, s1, ResponseDeliveryEvent::Normalize)?;
    let (s3, _) = l0_fsm_transition(cold, s2, ResponseDeliveryEvent::HarvestTools)?;
    let (_s4, _) = l0_fsm_transition(cold, s3, *event)?;
    Ok(outcome_for_decision(verdict.value, verdict.payload.refill_count))
}

/// Acyclic SESE 2-chip circuit binding `previous_response_id` history and enforcing
/// bounded refill policy (`max_refills = 1`).
#[appsdk_chip_compiler::compile_chips(typed)]
pub fn v4_protocol_continuation_bind_circuit(
) -> impl CompositeChip<V4ContinuationBindColdPolicy, ContinuationBindInput, ContinuationBindOutcome>
{
    StaticChain::bind_chips(
        "routecodex.v4.protocol.continuation_bind",
        "continuation-bind-input",
        "continuation-bind-outcome",
        [
            Chip::new(
                "routecodex.v4.l0.decide_flag_pla",
                "continuation-bind-input",
                "continuation-bind-verdict",
                Effect::Pure,
                step_decide_continuation,
            ),
            Chip::new(
                "routecodex.v4.l0.fsm_transition",
                "continuation-bind-verdict",
                "continuation-bind-outcome",
                Effect::Pure,
                step_advance_continuation,
            ),
        ],
    )
}
