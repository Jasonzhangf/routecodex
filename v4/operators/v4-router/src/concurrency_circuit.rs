// @chip:circuit-pure
//! SESE 2-chip typed circuit adjudicating provider concurrency admission,
//! backoff queue waiting, and busy-failover over `ActiveKeySlot` FSM.

use pipeline_runtime::ontology::{Chip, CompositeChip, Effect, StaticChain};
use pipeline_runtime::operators::flag_lut::{FlagRow, Tagged, ANY, IS, NOT};
use pipeline_runtime::operators::fsm::TransitionRow;
use pipeline_runtime::operators::{cmp, logic, lut, mux};
use v4_ontology::l0::{
    l0_decide_flag_pla, l0_fsm_transition, V4L0FlagPlaPolicy, V4L0FsmTransitionPolicy,
};
use v4_ontology::sealed::SealedState;
use v4_ontology::states::{
    ActiveKeySlotAction, ActiveKeySlotEvent, ActiveKeySlotState, ACTIVE_KEY_SLOT_TRANSITIONS,
};

const DEFAULT_WAIT_BACKOFF_MS: u64 = 250;
const MIN_WAIT_BACKOFF_MS: u64 = 10;

/// Exhaustive decision emitted by `CONCURRENCY_ADMIT_PLA`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AdmitDecision {
    AcquireImmediate,
    WaitBackoff,
    RejectBusyFailover,
}

/// Input facts driving `routecodex.v4.router.concurrency_admit`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConcurrencyAdmitInput {
    pub max_in_flight: Option<u32>,
    pub active_in_flight: usize,
    pub wait_until_slot: bool,
    pub elapsed_wait_ms: u64,
    pub acquire_timeout_ms: u64,
    pub wait_attempt: usize,
    pub backoff_ladder_ms: Vec<u64>,
}

/// Terminal admission outcome projected by `routecodex.v4.router.concurrency_admit`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConcurrencyAdmitOutcome {
    AcquireImmediate,
    WaitBackoff { wait_ms: u64 },
    RejectBusyFailover,
}

// Fact vector: [has_limit, has_free_slot, wait_until_slot, timed_out].
// Covers all 2^4 = 16 combinations with mutually exclusive rows.
// @table:decisions id=v4.decisions.concurrency_admit object=ActiveKeySlot hit=unique
pub const CONCURRENCY_ADMIT_PLA: &[FlagRow<AdmitDecision, 4>] = &[
    FlagRow {
        when: [NOT, ANY, ANY, ANY],
        out: AdmitDecision::AcquireImmediate,
    },
    FlagRow {
        when: [IS, IS, ANY, ANY],
        out: AdmitDecision::AcquireImmediate,
    },
    FlagRow {
        when: [IS, NOT, IS, NOT],
        out: AdmitDecision::WaitBackoff,
    },
    FlagRow {
        when: [IS, NOT, IS, IS],
        out: AdmitDecision::RejectBusyFailover,
    },
    FlagRow {
        when: [IS, NOT, NOT, ANY],
        out: AdmitDecision::RejectBusyFailover,
    },
];

const ADMIT_SLOT_EVENTS: &[(AdmitDecision, ActiveKeySlotEvent)] = &[
    (AdmitDecision::AcquireImmediate, ActiveKeySlotEvent::Lease),
    (AdmitDecision::WaitBackoff, ActiveKeySlotEvent::TripCooldown),
    (
        AdmitDecision::RejectBusyFailover,
        ActiveKeySlotEvent::TripCooldown,
    ),
];

/// Typed cold policy owning the concurrency PLA and `ActiveKeySlot` FSM table.
#[derive(Debug, Clone, Copy)]
pub struct V4ConcurrencyAdmitColdPolicy {
    pub pla_rows: &'static [FlagRow<AdmitDecision, 4>],
    pub transitions: &'static [TransitionRow<
        ActiveKeySlotState,
        ActiveKeySlotEvent,
        ActiveKeySlotAction,
    >],
}

pub const DEFAULT_CONCURRENCY_ADMIT_POLICY: V4ConcurrencyAdmitColdPolicy =
    V4ConcurrencyAdmitColdPolicy {
        pla_rows: CONCURRENCY_ADMIT_PLA,
        transitions: ACTIVE_KEY_SLOT_TRANSITIONS,
    };

impl V4L0FlagPlaPolicy<4> for V4ConcurrencyAdmitColdPolicy {
    type Decision = AdmitDecision;

    fn pla_rows(&self) -> &'static [FlagRow<Self::Decision, 4>] {
        self.pla_rows
    }
}

impl V4L0FsmTransitionPolicy<ActiveKeySlotState, ActiveKeySlotEvent, ActiveKeySlotAction>
    for V4ConcurrencyAdmitColdPolicy
{
    fn transitions(
        &self,
    ) -> &'static [TransitionRow<ActiveKeySlotState, ActiveKeySlotEvent, ActiveKeySlotAction>] {
        self.transitions
    }
}

fn step_decide_admission(
    cold: &V4ConcurrencyAdmitColdPolicy,
    input: ConcurrencyAdmitInput,
) -> Result<Tagged<AdmitDecision, ConcurrencyAdmitInput>, String> {
    let has_limit = cmp::is_some(&input.max_in_flight);
    let limit = input.max_in_flight.unwrap_or(0) as usize;
    let has_free_slot = cmp::lt(input.active_in_flight, limit);
    let timed_out = logic::not(cmp::lt(input.elapsed_wait_ms, input.acquire_timeout_ms));
    l0_decide_flag_pla(
        cold,
        Tagged {
            value: [has_limit, has_free_slot, input.wait_until_slot, timed_out],
            payload: input,
        },
    )
}

fn compute_wait_ms(input: &ConcurrencyAdmitInput) -> u64 {
    let ladder_len = input.backoff_ladder_ms.len();
    let has_ladder = cmp::gt(ladder_len, 0);
    let last_idx = ladder_len.saturating_sub(1);
    let clamped_idx = mux::mux2(cmp::lt(input.wait_attempt, last_idx), input.wait_attempt, last_idx);
    let raw_step = mux::mux2_owned(
        has_ladder,
        input
            .backoff_ladder_ms
            .get(clamped_idx)
            .copied()
            .unwrap_or(DEFAULT_WAIT_BACKOFF_MS),
        DEFAULT_WAIT_BACKOFF_MS,
    );
    let remaining = input.acquire_timeout_ms.saturating_sub(input.elapsed_wait_ms);
    let capped = mux::mux2(cmp::lt(raw_step, remaining), raw_step, remaining);
    mux::mux2(cmp::gt(capped, MIN_WAIT_BACKOFF_MS), capped, MIN_WAIT_BACKOFF_MS)
}

fn step_advance_slot_fsm(
    cold: &V4ConcurrencyAdmitColdPolicy,
    verdict: Tagged<AdmitDecision, ConcurrencyAdmitInput>,
) -> Result<Tagged<AdmitDecision, ConcurrencyAdmitInput>, String> {
    let (_, event) = lut::lookup_unique(ADMIT_SLOT_EVENTS, |(candidate, _)| {
        cmp::eq(*candidate, verdict.value)
    })
    .map_err(str::to_owned)?;
    let s0 = SealedState::<ActiveKeySlotState>::init();
    let (_s1, _) = l0_fsm_transition(cold, s0, *event)?;
    Ok(verdict)
}

fn step_project_wait_outcome(
    _cold: &V4ConcurrencyAdmitColdPolicy,
    verdict: Tagged<AdmitDecision, ConcurrencyAdmitInput>,
) -> Result<ConcurrencyAdmitOutcome, String> {
    let wait_ms = compute_wait_ms(&verdict.payload);
    let non_acquire = mux::mux2(
        cmp::eq(verdict.value, AdmitDecision::WaitBackoff),
        ConcurrencyAdmitOutcome::WaitBackoff { wait_ms },
        ConcurrencyAdmitOutcome::RejectBusyFailover,
    );
    Ok(mux::mux2(
        cmp::eq(verdict.value, AdmitDecision::AcquireImmediate),
        ConcurrencyAdmitOutcome::AcquireImmediate,
        non_acquire,
    ))
}

/// Acyclic SESE 3-chip circuit deciding immediate lease, backoff wait, or busy failover.
#[appsdk_chip_compiler::compile_chips(typed)]
pub fn v4_router_concurrency_admit_circuit(
) -> impl CompositeChip<V4ConcurrencyAdmitColdPolicy, ConcurrencyAdmitInput, ConcurrencyAdmitOutcome>
{
    StaticChain::bind_chips(
        "routecodex.v4.router.concurrency_admit",
        "concurrency-admit-input",
        "concurrency-admit-outcome",
        [
            Chip::new(
                "routecodex.v4.l0.decide_flag_pla",
                "concurrency-admit-input",
                "concurrency-admit-verdict",
                Effect::Pure,
                step_decide_admission,
            ),
            Chip::new(
                "routecodex.v4.l0.fsm_transition",
                "concurrency-admit-verdict",
                "concurrency-slot-transitioned",
                Effect::Pure,
                step_advance_slot_fsm,
            ),
            Chip::new(
                "routecodex.v4.router.concurrency_admit",
                "concurrency-slot-transitioned",
                "concurrency-admit-outcome",
                Effect::Pure,
                step_project_wait_outcome,
            ),
        ],
    )
}
