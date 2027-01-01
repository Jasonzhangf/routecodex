// @chip:circuit-pure
//! SESE 2-chip typed circuit governing `ServerSupervisor` transitions,
//! restart generation gating, and paired `HandoffLease` event projection.

use pipeline_runtime::ontology::{Chip, CompositeChip, Effect, StaticChain};
use pipeline_runtime::operators::flag_lut::{FlagRow, Tagged, ANY, IS, NOT};
use pipeline_runtime::operators::fsm::{self, TransitionRow};
use pipeline_runtime::operators::{cmp, lut, mux};
use v4_ontology::l0::{
    l0_decide_flag_pla, l0_fsm_transition, V4L0FlagPlaPolicy, V4L0FsmTransitionPolicy,
};
use v4_ontology::sealed::SealedState;
use v4_ontology::states::{
    HandoffLeaseAction, HandoffLeaseEvent, HandoffLeaseState, ServerSupervisorAction,
    ServerSupervisorEvent, ServerSupervisorState, HANDOFF_LEASE_TRANSITIONS,
    SERVER_SUPERVISOR_TRANSITIONS,
};

/// Input facts supplied to `routecodex.v4.lifecycle.step`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LifecycleStepInput {
    pub supervisor_state: ServerSupervisorState,
    pub event: ServerSupervisorEvent,
    pub generation: u64,
    pub has_healthy_child: bool,
}

/// Transition outcome emitted by `routecodex.v4.lifecycle.step`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LifecycleStepOutput {
    pub next_state: ServerSupervisorState,
    pub action: ServerSupervisorAction,
    pub next_generation: u64,
    pub lease_event: HandoffLeaseEvent,
}

/// Typed restart generation gate outcome emitted by `LIFECYCLE_GATE_PLA`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RestartGateDecision {
    BumpGeneration,
    KeepGeneration,
}

// Fact vector: [is_restart_event, has_healthy_child].
// Covers all 2^2 = 4 combinations with mutually exclusive rows.
// @table:decisions id=v4.decisions.lifecycle_restart_gate object=ServerSupervisor hit=unique
pub const LIFECYCLE_GATE_PLA: &[FlagRow<RestartGateDecision, 2>] = &[
    FlagRow {
        when: [IS, IS],
        out: RestartGateDecision::BumpGeneration,
    },
    FlagRow {
        when: [IS, NOT],
        out: RestartGateDecision::KeepGeneration,
    },
    FlagRow {
        when: [NOT, ANY],
        out: RestartGateDecision::KeepGeneration,
    },
];

// (supervisor_action, lease_event, lease_probe_sequence_from_active)
const LEASE_EVENT_PLAN: &[(
    ServerSupervisorAction,
    HandoffLeaseEvent,
    &[HandoffLeaseEvent],
)] = &[
    (
        ServerSupervisorAction::SpawnChild,
        HandoffLeaseEvent::Reattach,
        &[
            HandoffLeaseEvent::Checkpoint,
            HandoffLeaseEvent::Detach,
            HandoffLeaseEvent::Reattach,
        ],
    ),
    (
        ServerSupervisorAction::ServeTraffic,
        HandoffLeaseEvent::Resume,
        &[
            HandoffLeaseEvent::Checkpoint,
            HandoffLeaseEvent::Detach,
            HandoffLeaseEvent::Reattach,
            HandoffLeaseEvent::Resume,
        ],
    ),
    (
        ServerSupervisorAction::SwapChild,
        HandoffLeaseEvent::Checkpoint,
        &[HandoffLeaseEvent::Checkpoint],
    ),
    (
        ServerSupervisorAction::DrainInFlight,
        HandoffLeaseEvent::Detach,
        &[HandoffLeaseEvent::Checkpoint, HandoffLeaseEvent::Detach],
    ),
    (
        ServerSupervisorAction::StopChild,
        HandoffLeaseEvent::Close,
        &[HandoffLeaseEvent::Close],
    ),
    (
        ServerSupervisorAction::RecordFailure,
        HandoffLeaseEvent::Expire,
        &[HandoffLeaseEvent::Expire],
    ),
    (
        ServerSupervisorAction::ClearFailure,
        HandoffLeaseEvent::Close,
        &[HandoffLeaseEvent::Close],
    ),
];

/// Cold policy supplying lifecycle PLA rules and FSM transition tables.
#[derive(Debug, Clone, Copy)]
pub struct V4LifecycleStepColdPolicy {
    pub pla_rows: &'static [FlagRow<RestartGateDecision, 2>],
    pub supervisor_transitions: &'static [TransitionRow<
        ServerSupervisorState,
        ServerSupervisorEvent,
        ServerSupervisorAction,
    >],
    pub lease_transitions: &'static [TransitionRow<
        HandoffLeaseState,
        HandoffLeaseEvent,
        HandoffLeaseAction,
    >],
}

pub const DEFAULT_LIFECYCLE_STEP_POLICY: V4LifecycleStepColdPolicy = V4LifecycleStepColdPolicy {
    pla_rows: LIFECYCLE_GATE_PLA,
    supervisor_transitions: SERVER_SUPERVISOR_TRANSITIONS,
    lease_transitions: HANDOFF_LEASE_TRANSITIONS,
};

impl V4L0FlagPlaPolicy<2> for V4LifecycleStepColdPolicy {
    type Decision = RestartGateDecision;

    fn pla_rows(&self) -> &'static [FlagRow<Self::Decision, 2>] {
        self.pla_rows
    }
}

impl V4L0FsmTransitionPolicy<HandoffLeaseState, HandoffLeaseEvent, HandoffLeaseAction>
    for V4LifecycleStepColdPolicy
{
    fn transitions(
        &self,
    ) -> &'static [TransitionRow<HandoffLeaseState, HandoffLeaseEvent, HandoffLeaseAction>] {
        self.lease_transitions
    }
}

impl
    V4L0FsmTransitionPolicy<
        ServerSupervisorState,
        ServerSupervisorEvent,
        ServerSupervisorAction,
    > for V4LifecycleStepColdPolicy
{
    fn transitions(
        &self,
    ) -> &'static [TransitionRow<
        ServerSupervisorState,
        ServerSupervisorEvent,
        ServerSupervisorAction,
    >] {
        self.supervisor_transitions
    }
}

fn step_eval_restart_gate(
    cold: &V4LifecycleStepColdPolicy,
    input: LifecycleStepInput,
) -> Result<Tagged<RestartGateDecision, LifecycleStepInput>, String> {
    let is_restart_event = cmp::eq(input.event, ServerSupervisorEvent::RequestRestart);
    l0_decide_flag_pla(
        cold,
        Tagged {
            value: [is_restart_event, input.has_healthy_child],
            payload: input,
        },
    )
}

fn step_apply_lifecycle_fsm(
    cold: &V4LifecycleStepColdPolicy,
    gated: Tagged<RestartGateDecision, LifecycleStepInput>,
) -> Result<Result<LifecycleStepOutput, String>, String> {
    let input = gated.payload;
    let should_bump = cmp::eq(gated.value, RestartGateDecision::BumpGeneration);
    let sup = fsm::transition_reduce(
        cold.supervisor_transitions,
        input.supervisor_state,
        input.event,
    )
    .map_err(str::to_owned)?;
    let &(_act, lease_event, probe_seq) =
        lut::lookup_unique(LEASE_EVENT_PLAN, |(candidate, _, _)| {
            cmp::eq(*candidate, sup.action)
        })
        .map_err(str::to_owned)?;
    let _lease = probe_seq
        .iter()
        .copied()
        .try_fold(SealedState::<HandoffLeaseState>::init(), |state, ev| {
            l0_fsm_transition(cold, state, ev).map(|(next, _action)| next)
        })?;
    let next_generation = mux::mux2(
        should_bump,
        input.generation.saturating_add(1),
        input.generation,
    );
    Ok(Ok(LifecycleStepOutput {
        next_state: sup.to,
        action: sup.action,
        next_generation,
        lease_event,
    }))
}

/// SESE 2-chip circuit driving `ServerSupervisor` restart gating and lease transitions.
#[appsdk_chip_compiler::compile_chips(typed)]
pub fn v4_lifecycle_step_circuit(
) -> impl CompositeChip<V4LifecycleStepColdPolicy, LifecycleStepInput, Result<LifecycleStepOutput, String>>
{
    StaticChain::bind_chips(
        "routecodex.v4.lifecycle.step",
        "lifecycle-step-input",
        "lifecycle-step-output",
        [
            Chip::new(
                "routecodex.v4.l0.decide_flag_pla",
                "lifecycle-step-input",
                "lifecycle-gate-evaluated",
                Effect::Pure,
                step_eval_restart_gate,
            ),
            Chip::new(
                "routecodex.v4.l0.fsm_transition",
                "lifecycle-gate-evaluated",
                "lifecycle-step-output",
                Effect::Pure,
                step_apply_lifecycle_fsm,
            ),
        ],
    )
}
