// @chip:circuit-pure
//! Shared L0 chip kernels reused across RouteCodex V4 circuits.

use crate::sealed::{ObjectStateSpec, SealedState};
use pipeline_runtime::operators::{
    cmp,
    flag_lut::{self, FlagRow, FlagRowPolicy, Tagged},
    fsm::TransitionRow,
    lut,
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

/// Shared L0 helper resolving a decision enum to its FSM event through a unique
/// KV mapping slice and stepping `S::INITIAL`.
pub fn l0_lookup_and_step_fsm<C, D, P, S, E, A>(
    cold: &C,
    event_map: &[(D, E)],
    verdict: Tagged<D, P>,
) -> Result<Tagged<D, P>, String>
where
    C: V4L0FsmTransitionPolicy<S, E, A>,
    D: Copy + PartialEq + 'static,
    S: ObjectStateSpec,
    E: Copy + PartialEq + 'static,
    A: Copy + 'static,
{
    let (_, event) = lut::lookup_unique(event_map, |(candidate, _)| cmp::eq(*candidate, verdict.value))
        .map_err(str::to_owned)?;
    l0_fsm_transition(cold, SealedState::<S>::init(), *event)
        .map(|(_next_state, _action)| verdict)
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

/// Shared L0 unique-key lookup returning `fallback` when no row matches.
pub fn lut_or_default<K: Copy + PartialEq, V: Copy>(
    table: &[(K, V)],
    key: K,
    fallback: V,
) -> V {
    lut::lookup_unique(table, |(candidate, _)| cmp::eq(*candidate, key))
        .map(|(_, value)| *value)
        .unwrap_or(fallback)
}

/// Shared L0 parser returning a trimmed positive `u32` from optional raw text.
pub fn parse_positive_u32(raw: Option<&str>) -> Option<u32> {
    raw.and_then(|s| s.trim().parse::<u32>().ok())
        .filter(|value| cmp::gt(*value, 0))
}
