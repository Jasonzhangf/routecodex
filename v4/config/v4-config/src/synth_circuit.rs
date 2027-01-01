// @chip:circuit-pure
//! SESE 2-chip typed circuit determining how a server `default` route pool is synthesized.

use crate::tables::{DefaultPoolSource, DEFAULT_POOL_SYNTH_PLA};
use pipeline_runtime::ontology::{Chip, CompositeChip, Effect, StaticChain};
use pipeline_runtime::operators::flag_lut::{FlagRow, Tagged};
use pipeline_runtime::operators::fsm::TransitionRow;
use pipeline_runtime::operators::{cmp, mux};
use v4_ontology::l0::{l0_decide_flag_pla, l0_fsm_transition, V4L0FlagPlaPolicy, V4L0FsmTransitionPolicy};
use v4_ontology::sealed::SealedState;
use v4_ontology::states::{
    ConfigManifestAction, ConfigManifestEvent, ConfigManifestState, CONFIG_MANIFEST_TRANSITIONS,
};

/// Cold policy owning `DEFAULT_POOL_SYNTH_PLA` and the `ConfigManifest` transition table.
#[derive(Debug, Clone, Copy)]
pub struct V4DefaultPoolSynthColdPolicy {
    pub pla_rows: &'static [FlagRow<DefaultPoolSource, 4>],
    pub transitions: &'static [TransitionRow<
        ConfigManifestState,
        ConfigManifestEvent,
        ConfigManifestAction,
    >],
}

/// Canonical default-pool synthesis cold policy.
pub const DEFAULT_POOL_SYNTH_POLICY: V4DefaultPoolSynthColdPolicy = V4DefaultPoolSynthColdPolicy {
    pla_rows: DEFAULT_POOL_SYNTH_PLA,
    transitions: CONFIG_MANIFEST_TRANSITIONS,
};

impl V4DefaultPoolSynthColdPolicy {
    pub const fn canonical() -> Self {
        DEFAULT_POOL_SYNTH_POLICY
    }
}

impl V4L0FlagPlaPolicy<4> for V4DefaultPoolSynthColdPolicy {
    type Decision = DefaultPoolSource;

    fn pla_rows(&self) -> &'static [FlagRow<Self::Decision, 4>] {
        self.pla_rows
    }
}

impl V4L0FsmTransitionPolicy<ConfigManifestState, ConfigManifestEvent, ConfigManifestAction>
    for V4DefaultPoolSynthColdPolicy
{
    fn transitions(
        &self,
    ) -> &'static [TransitionRow<ConfigManifestState, ConfigManifestEvent, ConfigManifestAction>]
    {
        self.transitions
    }
}

/// Normalized boolean fact vector describing which route pools a server declares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RoutePoolsFacts {
    pub has_default: bool,
    pub has_main: bool,
    pub has_sub: bool,
    pub has_image: bool,
}

fn synth_eval_pla_01(
    policy: &V4DefaultPoolSynthColdPolicy,
    facts: RoutePoolsFacts,
) -> Result<Tagged<DefaultPoolSource, RoutePoolsFacts>, String> {
    l0_decide_flag_pla(
        policy,
        Tagged {
            value: [
                facts.has_default,
                facts.has_main,
                facts.has_sub,
                facts.has_image,
            ],
            payload: facts,
        },
    )
}

fn synth_probe_fsm_02(
    policy: &V4DefaultPoolSynthColdPolicy,
    verdict: Tagged<DefaultPoolSource, RoutePoolsFacts>,
) -> Result<DefaultPoolSource, String> {
    let event = mux::mux2(
        cmp::eq(verdict.value, DefaultPoolSource::MissingDefault),
        ConfigManifestEvent::ParseFail,
        ConfigManifestEvent::ParseOk,
    );
    let (_next, _action) = l0_fsm_transition(policy, SealedState::init(), event)?;
    Ok(verdict.value)
}

/// SESE 2-chip circuit resolving how a server `default` route pool is sourced.
#[appsdk_chip_compiler::compile_chips(typed)]
pub fn v4_config_synthesize_default_pool_circuit(
) -> impl CompositeChip<V4DefaultPoolSynthColdPolicy, RoutePoolsFacts, DefaultPoolSource> {
    StaticChain::bind_chips(
        "routecodex.v4.config.synthesize_default_pool",
        "route-pools-facts",
        "default-pool-verdict",
        [
            Chip::new(
                "routecodex.v4.l0.decide_flag_pla",
                "route-pools-facts",
                "default-pool-pla-verdict",
                Effect::Pure,
                synth_eval_pla_01,
            ),
            Chip::new(
                "routecodex.v4.l0.fsm_transition",
                "default-pool-pla-verdict",
                "default-pool-verdict",
                Effect::Pure,
                synth_probe_fsm_02,
            ),
        ],
    )
}
