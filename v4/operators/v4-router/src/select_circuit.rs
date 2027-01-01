// @chip:circuit-pure
//! SESE 2-chip typed circuit selecting an eligible provider target and minting
//! a linear `DispatchAuth` capability token from a leased `ActiveKeySlot`.

use pipeline_runtime::ontology::{Chip, CompositeChip, Effect, StaticChain};
use pipeline_runtime::operators::flag_lut::{FlagRow, Tagged, ANY, IS, NOT};
use pipeline_runtime::operators::fsm::TransitionRow;
use pipeline_runtime::operators::{cmp, logic, mux};
use v4_ontology::l0::{
    l0_decide_flag_pla, l0_fsm_transition, V4L0FlagPlaPolicy, V4L0FsmTransitionPolicy,
};
use v4_ontology::sealed::{issue_dispatch_auth, AttemptId, DispatchAuth, ProviderId, SealedState};
use v4_ontology::states::{
    ActiveKeySlotAction, ActiveKeySlotEvent, ActiveKeySlotState, ProviderHealthState,
    ACTIVE_KEY_SLOT_TRANSITIONS,
};

/// One routing candidate paired with its current health snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CandidateSpec {
    pub provider_id: ProviderId,
    pub model: String,
    pub key_alias: String,
    pub health: ProviderHealthState,
}

impl CandidateSpec {
    pub fn new(
        provider_id: ProviderId,
        model: String,
        key_alias: String,
        health: ProviderHealthState,
    ) -> Self {
        Self {
            provider_id,
            model,
            key_alias,
            health,
        }
    }
}

/// Input payload for `routecodex.v4.router.select_target`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RouteSelectInput {
    pub candidates: Vec<CandidateSpec>,
    pub excluded_providers: Vec<ProviderId>,
    pub attempt_id: AttemptId,
}

/// Authorized dispatch target carrying a single-use linear `DispatchAuth`.
#[derive(Debug, PartialEq, Eq)]
pub struct SelectedDispatch {
    pub provider_id: ProviderId,
    pub model: String,
    pub key_alias: String,
    pub auth: DispatchAuth,
}

/// Terminal outcome of one target-selection circuit execution.
#[derive(Debug, PartialEq, Eq)]
pub enum RouteSelectOutcome {
    Selected(SelectedDispatch),
    Exhausted,
}

// Fact vector: [is_excluded, is_healthy_or_degraded, is_probe].
// Covers all 2^3 = 8 combinations with mutually exclusive rows.
// @table:decisions id=v4.decisions.candidate_eligibility object=ProviderHealth hit=unique
pub const CANDIDATE_ELIGIBILITY_PLA: &[FlagRow<bool, 3>] = &[
    FlagRow {
        when: [IS, ANY, ANY],
        out: false,
    },
    FlagRow {
        when: [NOT, IS, ANY],
        out: true,
    },
    FlagRow {
        when: [NOT, NOT, IS],
        out: true,
    },
    FlagRow {
        when: [NOT, NOT, NOT],
        out: false,
    },
];

/// Cold policy owning the candidate-eligibility PLA and key-slot FSM table.
#[derive(Debug, Clone, Copy)]
pub struct V4RouterSelectColdPolicy {
    pub pla_rows: &'static [FlagRow<bool, 3>],
    pub slot_transitions: &'static [TransitionRow<
        ActiveKeySlotState,
        ActiveKeySlotEvent,
        ActiveKeySlotAction,
    >],
}

pub const DEFAULT_ROUTER_SELECT_POLICY: V4RouterSelectColdPolicy = V4RouterSelectColdPolicy {
    pla_rows: CANDIDATE_ELIGIBILITY_PLA,
    slot_transitions: ACTIVE_KEY_SLOT_TRANSITIONS,
};

impl V4L0FlagPlaPolicy<3> for V4RouterSelectColdPolicy {
    type Decision = bool;

    fn pla_rows(&self) -> &'static [FlagRow<Self::Decision, 3>] {
        self.pla_rows
    }
}

impl V4L0FsmTransitionPolicy<ActiveKeySlotState, ActiveKeySlotEvent, ActiveKeySlotAction>
    for V4RouterSelectColdPolicy
{
    fn transitions(
        &self,
    ) -> &'static [TransitionRow<ActiveKeySlotState, ActiveKeySlotEvent, ActiveKeySlotAction>] {
        self.slot_transitions
    }
}

fn candidate_eligibility_flags(
    candidate: &CandidateSpec,
    excluded_providers: &[ProviderId],
) -> [bool; 3] {
    let is_excluded = excluded_providers.contains(&candidate.provider_id);
    let is_healthy_or_degraded = logic::or(
        cmp::eq(candidate.health, ProviderHealthState::Healthy),
        cmp::eq(candidate.health, ProviderHealthState::Degraded),
    );
    let is_probe = cmp::eq(candidate.health, ProviderHealthState::HalfOpenProbe);
    [is_excluded, is_healthy_or_degraded, is_probe]
}

fn step_filter_eligible_candidate(
    cold: &V4RouterSelectColdPolicy,
    input: RouteSelectInput,
) -> Result<(Option<CandidateSpec>, AttemptId), String> {
    let excluded = input.excluded_providers;
    let selected = input
        .candidates
        .into_iter()
        .try_fold(None, |acc, candidate| {
            let flags = candidate_eligibility_flags(&candidate, &excluded);
            let verdict = l0_decide_flag_pla(
                cold,
                Tagged {
                    value: flags,
                    payload: candidate,
                },
            )?;
            let chosen = acc.or_else(|| mux::gate_opt(verdict.value, verdict.payload));
            Ok::<_, String>(chosen)
        })?;
    Ok((selected, input.attempt_id))
}

fn step_lease_and_mint_dispatch(
    cold: &V4RouterSelectColdPolicy,
    input: (Option<CandidateSpec>, AttemptId),
) -> Result<RouteSelectOutcome, String> {
    let (candidate_opt, attempt_id) = input;
    mux::mux_opt_lazy(
        candidate_opt,
        |candidate| {
            let idle = SealedState::<ActiveKeySlotState>::init();
            let (leased, _action) = l0_fsm_transition(cold, idle, ActiveKeySlotEvent::Lease)?;
            let auth = issue_dispatch_auth(&leased, candidate.provider_id.clone(), attempt_id)
                .map_err(str::to_owned)?;
            Ok(RouteSelectOutcome::Selected(SelectedDispatch {
                provider_id: candidate.provider_id,
                model: candidate.model,
                key_alias: candidate.key_alias,
                auth,
            }))
        },
        || Ok(RouteSelectOutcome::Exhausted),
    )
}

/// SESE 2-chip circuit selecting the first eligible candidate and minting `DispatchAuth`.
#[appsdk_chip_compiler::compile_chips(typed)]
pub fn v4_router_select_circuit(
) -> impl CompositeChip<V4RouterSelectColdPolicy, RouteSelectInput, RouteSelectOutcome> {
    StaticChain::bind_chips(
        "routecodex.v4.router.select_target",
        "route-select-input",
        "route-select-outcome",
        [
            Chip::new(
                "routecodex.v4.l0.decide_flag_pla",
                "route-select-input",
                "eligible-candidate-opt",
                Effect::Pure,
                step_filter_eligible_candidate,
            ),
            Chip::new(
                "routecodex.v4.l0.fsm_transition",
                "eligible-candidate-opt",
                "route-select-outcome",
                Effect::Pure,
                step_lease_and_mint_dispatch,
            ),
        ],
    )
}
