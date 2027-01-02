// @chip:circuit-pure
//! SESE 2-chip typed circuit adjudicating Error01-06 recovery and sealed
//! terminal projection without leaking raw upstream error statuses or bodies.

use pipeline_runtime::ontology::{Chip, CompositeChip, Effect, StaticChain};
use pipeline_runtime::operators::flag_lut::{FlagRow, Tagged, ANY, IS, NOT};
use pipeline_runtime::operators::fsm::TransitionRow;
use pipeline_runtime::operators::{cmp, logic, lut, mux};
use v4_ontology::l0::{
    l0_decide_flag_pla, l0_fsm_transition, V4L0FlagPlaPolicy, V4L0FsmTransitionPolicy,
};
use v4_ontology::sealed::{ProviderId, SealedState};
use v4_ontology::states::{
    ErrorSettlementAction, ErrorSettlementEvent, ErrorSettlementState, ProviderHealthEvent,
    ERROR_SETTLEMENT_TRANSITIONS,
};

/// Normalized source class raised at Error01.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorSourceKind {
    UpstreamHttp,
    EmptyResponse502,
    TransportError,
    RequestInvalid,
}

/// Source facts fed into `routecodex.v4.error.adjudicate`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ErrorSourceFacts {
    pub kind: ErrorSourceKind,
    pub status: Option<u16>,
    pub has_remaining_candidate: bool,
    pub provider_id: Option<ProviderId>,
}

/// Sealed Error06 terminal payload (strictly private fields, no `Deserialize`/`Default`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SealedError06Terminal {
    status: u16,
    code: &'static str,
    message: String,
    provider_id: Option<ProviderId>,
    health_event: Option<ProviderHealthEvent>,
}

impl SealedError06Terminal {
    pub fn status(&self) -> u16 {
        self.status
    }

    pub fn code(&self) -> &'static str {
        self.code
    }

    pub fn message(&self) -> &str {
        &self.message
    }

    pub fn provider_id(&self) -> Option<ProviderId> {
        self.provider_id.clone()
    }

    pub fn health_event(&self) -> Option<ProviderHealthEvent> {
        self.health_event
    }
}

/// Adjudicated Error05/Error06 outcome.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ErrorSettlementOutcome {
    RecoverNextProvider {
        exclude_provider: Option<ProviderId>,
        health_event: Option<ProviderHealthEvent>,
        reason_code: &'static str,
    },
    TerminalAbort(SealedError06Terminal),
}

/// Table-selected recovery/abort plan produced by `ERROR_RECOVERY_PLA`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorPlan {
    RecoverWithCooldown,
    RecoverHealthNeutral,
    AbortExhausted,
    AbortInvalidRequest,
}

const RECOVERABLE_HTTP_STATUSES: &[u16] = &[400, 401, 403, 404, 408, 422, 429];

// Fact vector: [is_request_invalid, is_recoverable_upstream, is_empty_502, has_remaining_candidate].
// Covers all 2^4 = 16 combinations with mutually exclusive rows.
// @table:decisions id=v4.decisions.error_recovery object=ErrorSettlement hit=unique
pub const ERROR_RECOVERY_PLA: &[FlagRow<ErrorPlan, 4>] = &[
    FlagRow {
        when: [IS, ANY, ANY, ANY],
        out: ErrorPlan::AbortInvalidRequest,
    },
    FlagRow {
        when: [NOT, ANY, IS, IS],
        out: ErrorPlan::RecoverHealthNeutral,
    },
    FlagRow {
        when: [NOT, IS, NOT, IS],
        out: ErrorPlan::RecoverWithCooldown,
    },
    FlagRow {
        when: [NOT, NOT, NOT, IS],
        out: ErrorPlan::AbortExhausted,
    },
    FlagRow {
        when: [NOT, ANY, ANY, NOT],
        out: ErrorPlan::AbortExhausted,
    },
];

// (plan, terminal_status, reason_or_error_code, terminal_message, health_event, final_fsm_event)
const ERROR_PLAN_TABLE: &[(
    ErrorPlan,
    Option<u16>,
    &str,
    &str,
    Option<ProviderHealthEvent>,
    ErrorSettlementEvent,
)] = &[
    (
        ErrorPlan::RecoverWithCooldown,
        None,
        "ERR_UPSTREAM_RECOVER",
        "upstream failure; rotating to next candidate",
        Some(ProviderHealthEvent::TripCooldown),
        ErrorSettlementEvent::SelectRecover,
    ),
    (
        ErrorPlan::RecoverHealthNeutral,
        None,
        "ERR_EMPTY_RESPONSE_502",
        "empty response 502; rotating health-neutrally",
        None,
        ErrorSettlementEvent::SelectRecover,
    ),
    (
        ErrorPlan::AbortExhausted,
        Some(502),
        "ERR_UPSTREAM_EXHAUSTED",
        "all upstream candidates exhausted",
        None,
        ErrorSettlementEvent::ProjectTerminal,
    ),
    (
        ErrorPlan::AbortInvalidRequest,
        Some(400),
        "ERR_REQUEST_INVALID",
        "request rejected before upstream dispatch",
        None,
        ErrorSettlementEvent::ProjectTerminal,
    ),
];

/// Cold policy owning `ERROR_RECOVERY_PLA` and `ERROR_SETTLEMENT_TRANSITIONS`.
#[derive(Debug, Clone, Copy)]
pub struct V4ErrorAdjudicateColdPolicy {
    pub pla_rows: &'static [FlagRow<ErrorPlan, 4>],
    pub settlement_transitions: &'static [TransitionRow<
        ErrorSettlementState,
        ErrorSettlementEvent,
        ErrorSettlementAction,
    >],
}

pub const DEFAULT_ERROR_ADJUDICATE_POLICY: V4ErrorAdjudicateColdPolicy =
    V4ErrorAdjudicateColdPolicy {
        pla_rows: ERROR_RECOVERY_PLA,
        settlement_transitions: ERROR_SETTLEMENT_TRANSITIONS,
    };

impl V4L0FlagPlaPolicy<4> for V4ErrorAdjudicateColdPolicy {
    type Decision = ErrorPlan;

    fn pla_rows(&self) -> &'static [FlagRow<Self::Decision, 4>] {
        self.pla_rows
    }
}

impl V4L0FsmTransitionPolicy<ErrorSettlementState, ErrorSettlementEvent, ErrorSettlementAction>
    for V4ErrorAdjudicateColdPolicy
{
    fn transitions(
        &self,
    ) -> &'static [TransitionRow<ErrorSettlementState, ErrorSettlementEvent, ErrorSettlementAction>]
    {
        self.settlement_transitions
    }
}

fn error_source_flags(facts: &ErrorSourceFacts) -> [bool; 4] {
    let is_request_invalid = cmp::eq(facts.kind, ErrorSourceKind::RequestInvalid);
    let is_empty_502 = cmp::eq(facts.kind, ErrorSourceKind::EmptyResponse502);
    let is_transport = cmp::eq(facts.kind, ErrorSourceKind::TransportError);
    let status_code = facts.status.unwrap_or(0);
    let recoverable_http = logic::and(
        cmp::eq(facts.kind, ErrorSourceKind::UpstreamHttp),
        logic::or(
            cmp::in_range_incl(status_code, 500, 599),
            RECOVERABLE_HTTP_STATUSES.contains(&status_code),
        ),
    );
    let is_recoverable_upstream = logic::or(is_transport, recoverable_http);
    [
        is_request_invalid,
        is_recoverable_upstream,
        is_empty_502,
        facts.has_remaining_candidate,
    ]
}

fn step_classify_error_plan(
    cold: &V4ErrorAdjudicateColdPolicy,
    facts: ErrorSourceFacts,
) -> Result<Tagged<ErrorPlan, (Option<ProviderId>, Option<ProviderHealthEvent>)>, String> {
    let flags = error_source_flags(&facts);
    let terminal_health = mux::mux2(
        cmp::eq(facts.kind, ErrorSourceKind::TransportError),
        Some(ProviderHealthEvent::TripCooldown),
        None,
    );
    l0_decide_flag_pla(
        cold,
        Tagged {
            value: flags,
            payload: (facts.provider_id, terminal_health),
        },
    )
}

fn step_settle_error_outcome(
    cold: &V4ErrorAdjudicateColdPolicy,
    classified: Tagged<ErrorPlan, (Option<ProviderId>, Option<ProviderHealthEvent>)>,
) -> Result<ErrorSettlementOutcome, String> {
    let &(_plan, terminal_status, code, message, health_event, final_event) =
        lut::lookup_unique(ERROR_PLAN_TABLE, |(candidate, _, _, _, _, _)| {
            cmp::eq(*candidate, classified.value)
        })
        .map_err(str::to_owned)?;
    let settled = [
        ErrorSettlementEvent::Classify,
        ErrorSettlementEvent::EvaluateTargetLocal,
        ErrorSettlementEvent::CheckExhaustion,
        ErrorSettlementEvent::DecideExecution,
        final_event,
    ]
    .into_iter()
    .try_fold(SealedState::<ErrorSettlementState>::init(), |state, event| {
        l0_fsm_transition(cold, state, event).map(|(next, _action)| next)
    })?;
    let expected = mux::mux2(
        cmp::is_some(&terminal_status),
        ErrorSettlementState::Err06TerminalProjected,
        ErrorSettlementState::RecoverNextAttempt,
    );
    mux::require(
        cmp::eq(settled.state(), expected),
        "ERROR_SETTLEMENT_FINAL_STATE_MISMATCH",
    )
    .map_err(str::to_owned)?;
    let (provider_id, terminal_health) = classified.payload;
    Ok(mux::mux_opt_lazy(
        terminal_status,
        |status| {
            ErrorSettlementOutcome::TerminalAbort(SealedError06Terminal {
                status,
                code,
                message: message.to_owned(),
                provider_id: provider_id.clone(),
                health_event: terminal_health,
            })
        },
        || ErrorSettlementOutcome::RecoverNextProvider {
            exclude_provider: provider_id.clone(),
            health_event,
            reason_code: code,
        },
    ))
}

/// SESE 2-chip circuit adjudicating Error01-06 recovery or sealed terminal abort.
#[appsdk_chip_compiler::compile_chips(typed)]
pub fn v4_error_adjudicate_circuit(
) -> impl CompositeChip<V4ErrorAdjudicateColdPolicy, ErrorSourceFacts, ErrorSettlementOutcome> {
    StaticChain::bind_chips(
        "routecodex.v4.error.adjudicate",
        "error-source-facts",
        "error-settlement-outcome",
        [
            Chip::new(
                "routecodex.v4.l0.decide_flag_pla",
                "error-source-facts",
                "error-plan-classified",
                Effect::Pure,
                step_classify_error_plan,
            ),
            Chip::new(
                "routecodex.v4.l0.fsm_transition",
                "error-plan-classified",
                "error-settlement-outcome",
                Effect::Pure,
                step_settle_error_outcome,
            ),
        ],
    )
}
