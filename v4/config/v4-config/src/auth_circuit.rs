// @chip:circuit-pure
//! SESE 2-chip typed circuit adjudicating provider static-auth entries.

use crate::manifest::ConfigError;
use crate::schema::RawAuthEntry;
use crate::tables::{verdict_to_result, AuthAdmissionVerdict, AUTH_ADMISSION_PLA};
use pipeline_runtime::ontology::{Chip, CompositeChip, Effect, StaticChain};
use pipeline_runtime::operators::flag_lut::{FlagRow, Tagged};
use pipeline_runtime::operators::{identity, logic, mux, parse_gate};
use v4_ontology::l0::{l0_decide_flag_pla, V4L0FlagPlaPolicy};

/// Cold policy owning the active auth-admission PLA table.
#[derive(Debug, Clone, Copy)]
pub struct V4ConfigAuthColdPolicy {
    pub rules: &'static [FlagRow<AuthAdmissionVerdict, 3>],
}

/// Alias matching the L0 auth-policy naming convention.
pub type V4L0AuthColdPolicy = V4ConfigAuthColdPolicy;

impl V4ConfigAuthColdPolicy {
    pub const fn canonical() -> Self {
        Self {
            rules: AUTH_ADMISSION_PLA,
        }
    }
}

impl V4L0FlagPlaPolicy<3> for V4ConfigAuthColdPolicy {
    type Decision = AuthAdmissionVerdict;

    fn pla_rows(&self) -> &'static [FlagRow<Self::Decision, 3>] {
        self.rules
    }
}

/// Normalized boolean fact vector fed into `v4_config_auth_adjudicate_circuit`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AuthEntryFacts {
    pub is_oauth_type: bool,
    pub has_static_secret: bool,
    pub has_alias: bool,
}

impl AuthEntryFacts {
    pub(crate) fn from_raw(auth_type: &str, entry: &RawAuthEntry) -> Self {
        let direct_secret = parse_gate::first_non_empty(&[
            entry.env.as_deref(),
            entry.api_key.as_deref(),
            entry.token_file.as_deref(),
        ])
        .is_some();
        let pair_secret = logic::and(
            parse_gate::first_non_empty(&[entry.secret_file.as_deref()]).is_some(),
            parse_gate::first_non_empty(&[entry.secret_key.as_deref()]).is_some(),
        );
        Self {
            is_oauth_type: identity::key_eq(auth_type, "oauth"),
            has_static_secret: logic::or(direct_secret, pair_secret),
            has_alias: logic::not(entry.alias.trim().is_empty()),
        }
    }

    fn as_flags(self) -> [bool; 3] {
        [self.is_oauth_type, self.has_static_secret, self.has_alias]
    }
}

fn auth_eval_pla_01(
    policy: &V4ConfigAuthColdPolicy,
    facts: AuthEntryFacts,
) -> Result<AuthAdmissionVerdict, String> {
    let tagged = Tagged {
        value: facts.as_flags(),
        payload: (),
    };
    l0_decide_flag_pla(policy, tagged).map(|out| out.value)
}

fn auth_map_verdict_02(
    _policy: &V4ConfigAuthColdPolicy,
    verdict: AuthAdmissionVerdict,
) -> Result<Result<AuthAdmissionVerdict, ConfigError>, String> {
    Ok(verdict_to_result(verdict))
}

/// SESE 2-chip circuit adjudicating one provider auth entry against `AUTH_ADMISSION_PLA`.
#[appsdk_chip_compiler::compile_chips(typed)]
pub fn v4_config_auth_adjudicate_circuit() -> impl CompositeChip<V4ConfigAuthColdPolicy, AuthEntryFacts, Result<AuthAdmissionVerdict, ConfigError>> {
    StaticChain::bind_chips(
        "routecodex.v4.config.auth_adjudicate",
        "auth_entry_facts",
        "auth_admission_result",
        [
            Chip::new(
                "routecodex.v4.l0.decide_flag_pla",
                "auth_entry_facts",
                "auth_admission_verdict",
                Effect::Pure,
                auth_eval_pla_01,
            ),
            Chip::new(
                "auth_map_verdict_02",
                "auth_admission_verdict",
                "auth_admission_result",
                Effect::Pure,
                auth_map_verdict_02,
            ),
        ],
    )
}

pub(crate) fn validate_provider_auth(
    policy: &V4ConfigAuthColdPolicy,
    provider_name: &str,
    auth_type: &str,
    entries: &[RawAuthEntry],
) -> Result<(), ConfigError> {
    let circuit = v4_config_auth_adjudicate_circuit();
    let is_oauth = identity::key_eq(auth_type, "oauth");
    mux::select_result(
        logic::not(is_oauth),
        (),
        ConfigError::new(
            "CFG_AUTH_OAUTH_UNSUPPORTED",
            format!("provider `{provider_name}` uses unsupported oauth auth type"),
        ),
    )?;
    mux::select_result(
        logic::not(entries.is_empty()),
        (),
        ConfigError::new(
            "CFG_AUTH_EMPTY_ENTRIES",
            format!("provider `{provider_name}` must declare at least one static auth entry"),
        ),
    )?;
    entries.iter().try_fold((), |(), entry| {
        let facts = AuthEntryFacts::from_raw(auth_type, entry);
        circuit
            .run(policy, facts)
            .map_err(|err| ConfigError::new("CFG_AUTH_CIRCUIT_ERROR", err))?
            .map(|_| ())
    })
}
