// @chip:circuit-pure
//! Pure zero-branch OAuth bearer adjudication circuit (`routecodex.v3.oauth.resolve_bearer`)
//! backed by `@table:decisions`, shared `L0` PLA chip `routecodex.v3.l0.decide_flag_pla`,
//! and AppSDK combinational operators (`cmp`, `logic`, `lut`, `mux`).

use appsdk_chip_compiler::compile_chips;
use pipeline_runtime::ontology::{Chip, CompositeChip, Effect, StaticChain};
use pipeline_runtime::operators::{cmp, logic, lut, mux};
use routecodex_v3_fsm::decide_one;
use routecodex_v3_fsm::l0_chips::{l0_decide_flag_pla, V3L0FlagPlaPolicy, V3L0FlagPlaRow};

pub(crate) const REJECTED_REFRESH_RETRY_DELAY: std::time::Duration =
    std::time::Duration::from_secs(2);

pub type V3OAuthGenerationRuleRow = (
    bool,
    Option<bool>,
    Option<bool>,
    Option<V3OAuthBearerDecision>,
);
pub type V3OAuthCooldownRuleRow = (bool, Option<V3OAuthBearerDecision>);
pub type V3OAuthBearerRuleRow = (bool, Option<bool>, V3OAuthBearerDecision);

// @table:decisions object=OAuthGenerationGate module=oauth
#[rustfmt::skip]
pub const DEFAULT_OAUTH_GENERATION_RULES: &[V3OAuthGenerationRuleRow] = &[
    (false, None,        None,        Some(V3OAuthBearerDecision::MissingAccessToken)),
    (true,  Some(true),  Some(false), Some(V3OAuthBearerDecision::ReuseAlreadyRotatedBearer)),
    (true,  Some(true),  Some(true),  None),
    (true,  Some(false), None,        None),
];

// @table:decisions object=OAuthGenerationGatePla module=oauth
#[rustfmt::skip]
const DEFAULT_OAUTH_GENERATION_PLA_ROWS: &[V3L0FlagPlaRow<Option<V3OAuthBearerDecision>>] = &[
    (&[Some(false), None,        None       ], Some(V3OAuthBearerDecision::MissingAccessToken)),
    (&[Some(true),  Some(true),  Some(false)], Some(V3OAuthBearerDecision::ReuseAlreadyRotatedBearer)),
    (&[Some(true),  Some(true),  Some(true) ], None),
    (&[Some(true),  Some(false), None       ], None),
];

// @table:decisions object=OAuthRejectionCooldown module=oauth
#[rustfmt::skip]
pub const DEFAULT_OAUTH_COOLDOWN_RULES: &[V3OAuthCooldownRuleRow] = &[
    (true,  Some(V3OAuthBearerDecision::RejectWithinRetryCooldown)),
    (false, None),
];

// @table:decisions object=OAuthBearerDecision module=oauth
#[rustfmt::skip]
pub const DEFAULT_OAUTH_BEARER_DECISION_RULES: &[V3OAuthBearerRuleRow] = &[
    (true,  None,        V3OAuthBearerDecision::RefreshOutOfDecision),
    (false, Some(true),  V3OAuthBearerDecision::RefreshOutOfDecision),
    (false, Some(false), V3OAuthBearerDecision::IssueCurrentBearer),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct V3OAuthDecisionColdPolicy {
    pub refresh_before_seconds: u64,
    pub rejected_retry_cooldown_ms: u64,
    pub generation_rules: &'static [V3OAuthGenerationRuleRow],
    pub cooldown_rules: &'static [V3OAuthCooldownRuleRow],
    pub bearer_decision_rules: &'static [V3OAuthBearerRuleRow],
}

impl Default for V3OAuthDecisionColdPolicy {
    fn default() -> Self {
        Self {
            refresh_before_seconds: 300,
            rejected_retry_cooldown_ms: u64::try_from(REJECTED_REFRESH_RETRY_DELAY.as_millis())
                .unwrap_or(2_000),
            generation_rules: DEFAULT_OAUTH_GENERATION_RULES,
            cooldown_rules: DEFAULT_OAUTH_COOLDOWN_RULES,
            bearer_decision_rules: DEFAULT_OAUTH_BEARER_DECISION_RULES,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct V3OAuthDecisionFacts {
    pub has_non_empty_access_token: bool,
    pub has_rejected_witness: bool,
    pub rejected_matches_loaded_generation: bool,
    pub failed_generation_matches_loaded: bool,
    pub failure_elapsed_ms: Option<u64>,
    pub expires_at_epoch_s: Option<i64>,
    pub now_epoch_s: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3OAuthBearerDecision {
    MissingAccessToken,
    ReuseAlreadyRotatedBearer,
    RejectWithinRetryCooldown,
    RefreshOutOfDecision,
    IssueCurrentBearer,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OAuthGenerationValidatedPort {
    short_circuit: Option<V3OAuthBearerDecision>,
    facts: V3OAuthDecisionFacts,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OAuthCooldownCheckedPort {
    short_circuit: Option<V3OAuthBearerDecision>,
    facts: V3OAuthDecisionFacts,
}

const _: () = assert!(std::mem::size_of::<V3OAuthDecisionFacts>() <= 128);
const _: () = assert!(std::mem::size_of::<OAuthGenerationValidatedPort>() <= 128);
const _: () = assert!(std::mem::size_of::<OAuthCooldownCheckedPort>() <= 128);
const _: () = assert!(std::mem::size_of::<V3OAuthBearerDecision>() <= 128);

impl V3L0FlagPlaPolicy<V3OAuthDecisionFacts, OAuthGenerationValidatedPort>
    for V3OAuthDecisionColdPolicy
{
    type Decision = Option<V3OAuthBearerDecision>;
    type Flags = [bool; 3];

    fn pla_rows(&self) -> &'static [V3L0FlagPlaRow<Self::Decision>] {
        DEFAULT_OAUTH_GENERATION_PLA_ROWS
    }

    fn extract_flags(&self, facts: &V3OAuthDecisionFacts) -> Self::Flags {
        [
            facts.has_non_empty_access_token,
            facts.has_rejected_witness,
            facts.rejected_matches_loaded_generation,
        ]
    }

    fn project_pla_output(
        &self,
        facts: V3OAuthDecisionFacts,
        pla_default: Self::Decision,
    ) -> Result<OAuthGenerationValidatedPort, String> {
        let short_circuit = mux::mux2_lazy(
            std::ptr::eq(self.generation_rules, DEFAULT_OAUTH_GENERATION_RULES),
            (self.generation_rules, facts, pla_default),
            |(_, _, resolved)| Ok(resolved),
            |(rules, facts, _)| {
                decide_one(
                    rules,
                    |(has_tok, has_rej, rej_matches, _)| {
                        logic::and3(
                            cmp::eq(*has_tok, facts.has_non_empty_access_token),
                            lut::cell_eq(*has_rej, facts.has_rejected_witness),
                            lut::cell_eq(*rej_matches, facts.rejected_matches_loaded_generation),
                        )
                    },
                    |(_, _, _, decision)| *decision,
                )
                .map_err(|_| "OAuth generation decision table ambiguous or incomplete".to_string())
            },
        )?;
        Ok(OAuthGenerationValidatedPort {
            short_circuit,
            facts,
        })
    }

    fn pla_error(&self) -> &'static str {
        "OAuth generation decision table ambiguous or incomplete"
    }
}

fn chip_enforce_oauth_rejection_cooldown(
    cold: &V3OAuthDecisionColdPolicy,
    port: OAuthGenerationValidatedPort,
) -> Result<OAuthCooldownCheckedPort, String> {
    let short_circuit = mux::mux_opt_lazy(
        port.short_circuit,
        |existing| Ok(Some(existing)),
        || {
            let within_window = port
                .facts
                .failure_elapsed_ms
                .is_some_and(|elapsed| cmp::lt(elapsed, cold.rejected_retry_cooldown_ms));
            let in_cooldown = logic::and3(
                port.facts.has_rejected_witness,
                port.facts.failed_generation_matches_loaded,
                within_window,
            );
            decide_one(
                cold.cooldown_rules,
                |(active, _)| cmp::eq(*active, in_cooldown),
                |(_, decision)| *decision,
            )
            .map_err(|_| "OAuth rejection cooldown table ambiguous or incomplete".to_string())
        },
    )?;
    Ok(OAuthCooldownCheckedPort {
        short_circuit,
        facts: port.facts,
    })
}

fn chip_decide_oauth_bearer_or_refresh(
    cold: &V3OAuthDecisionColdPolicy,
    port: OAuthCooldownCheckedPort,
) -> Result<V3OAuthBearerDecision, String> {
    mux::mux_opt_lazy(port.short_circuit, Ok, || {
        let lead = i64::try_from(cold.refresh_before_seconds).unwrap_or(i64::MAX);
        let deadline = port.facts.now_epoch_s.saturating_add(lead);
        let expiring = port
            .facts
            .expires_at_epoch_s
            .is_some_and(|exp| cmp::le(exp, deadline));
        decide_one(
            cold.bearer_decision_rules,
            |(rejected, exp, _)| {
                logic::and(
                    cmp::eq(*rejected, port.facts.has_rejected_witness),
                    lut::cell_eq(*exp, expiring),
                )
            },
            |(_, _, decision)| *decision,
        )
        .map_err(|_| "OAuth bearer decision table ambiguous".to_string())
    })
}

#[compile_chips(typed)]
pub fn v3_oauth_resolve_bearer_circuit(
) -> impl CompositeChip<V3OAuthDecisionColdPolicy, V3OAuthDecisionFacts, V3OAuthBearerDecision> {
    StaticChain::bind_chips(
        "routecodex.v3.oauth.resolve_bearer",
        "oauth-decision-facts",
        "oauth-bearer-decision",
        [
            Chip::new(
                "routecodex.v3.l0.decide_flag_pla",
                "oauth-decision-facts",
                "oauth-generation-validated",
                Effect::Pure,
                l0_decide_flag_pla,
            ),
            Chip::new(
                "enforce_oauth_rejection_cooldown",
                "oauth-generation-validated",
                "oauth-cooldown-checked",
                Effect::Pure,
                chip_enforce_oauth_rejection_cooldown,
            ),
            Chip::new(
                "decide_oauth_bearer_or_refresh",
                "oauth-cooldown-checked",
                "oauth-bearer-decision",
                Effect::Pure,
                chip_decide_oauth_bearer_or_refresh,
            ),
        ],
    )
}
