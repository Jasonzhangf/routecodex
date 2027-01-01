// @chip:circuit-pure
//! Shared L0 chip kernels reused across RouteCodex V4 circuits.

use crate::sealed::{ObjectStateSpec, SealedState};
use pipeline_runtime::operators::{
    flag_lut::{self, FlagRow, FlagRowPolicy, Tagged},
    fsm::TransitionRow,
};

/// Cold policy supplying a static FSM transition table for one managed object.
pub trait V4L0FsmTransitionPolicy<
    S: ObjectStateSpec,
    E: Copy + PartialEq + 'static,
    A: Copy + 'static,
>
{
    fn transitions(&self) -> &'static [TransitionRow<S, E, A>];
}

/// Shared L0 chip (`routecodex.v4.l0.fsm_transition`): advance one sealed state
/// through the cold policy's static `TransitionRow` slice.
pub fn l0_fsm_transition<C, S, E, A>(
    cold: &C,
    state: SealedState<S>,
    event: E,
) -> Result<(SealedState<S>, A), String>
where
    C: V4L0FsmTransitionPolicy<S, E, A>,
    S: ObjectStateSpec,
    E: Copy + PartialEq + 'static,
    A: Copy + 'static,
{
    state.advance(cold.transitions(), event).map_err(str::to_owned)
}

/// Cold policy supplying a static boolean PLA truth table.
pub trait V4L0FlagPlaPolicy<const N: usize> {
    type Decision: Copy + 'static;

    fn pla_rows(&self) -> &'static [FlagRow<Self::Decision, N>];
}

/// Shared L0 chip (`routecodex.v4.l0.decide_flag_pla`): evaluate a fixed-width
/// boolean fact vector against the cold policy's `FlagRow` table.
pub fn l0_decide_flag_pla<C, P, const N: usize>(
    cold: &C,
    input: Tagged<[bool; N], P>,
) -> Result<Tagged<C::Decision, P>, String>
where
    C: V4L0FlagPlaPolicy<N>,
{
    let policy = FlagRowPolicy {
        rules: cold.pla_rows(),
    };
    flag_lut::decide_flag_row(&policy, input)
}
