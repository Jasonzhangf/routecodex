// @chip:circuit-pure
//! Shared L0 chip kernels reused across RouteCodex V4 circuits,
//! re-exported directly from `pipeline_runtime::sealed`.

pub use pipeline_runtime::sealed::{
    decide_flag_pla as l0_decide_flag_pla, sealed_fsm_transition as l0_fsm_transition,
    FlagPlaPolicy as V4L0FlagPlaPolicy, FsmTransitionPolicy as V4L0FsmTransitionPolicy,
};
