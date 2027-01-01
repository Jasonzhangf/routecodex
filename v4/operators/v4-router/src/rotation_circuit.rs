// @chip:circuit-pure
//! SESE 3-chip typed circuit adjudicating per-model estimated-turn exclusion
//! and sliding `account_rotation` key-window selection over `ProviderHealth`.

use pipeline_runtime::ontology::{Chip, CompositeChip, Effect, StaticChain};
use pipeline_runtime::operators::flag_lut::{FlagRow, Tagged, ANY, IS, NOT};
use pipeline_runtime::operators::fsm::TransitionRow;
use pipeline_runtime::operators::{cmp, logic, mux};
use serde_json::Value;
use v4_ontology::l0::{
    l0_decide_flag_pla, l0_lookup_and_step_fsm, V4L0FlagPlaPolicy, V4L0FsmTransitionPolicy,
};
use v4_ontology::states::{
    ProviderHealthAction, ProviderHealthEvent, ProviderHealthState, PROVIDER_HEALTH_TRANSITIONS,
};

/// Exhaustive decision emitted by `TURN_WINDOW_FILTER_PLA`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TurnWindowDecision {
    ExcludeOverTurnLimit,
    AllowActiveWindow,
    AllowAllKeys,
}

/// Input facts driving `routecodex.v4.router.turn_window_filter`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnWindowInput {
    pub estimated_turns: u64,
    pub turn_limit: Option<u64>,
    pub rotation_members: Vec<String>,
    pub period_ms: u64,
    pub active_size: usize,
    pub now_ms: u64,
}

/// Terminal decision projected by `routecodex.v4.router.turn_window_filter`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnWindowOutcome {
    pub decision: TurnWindowDecision,
    pub active_members: Vec<String>,
}

// Fact vector: [has_turn_limit, exceeds_turn_limit, has_rotation_window].
// Covers all 2^3 = 8 combinations with mutually exclusive rows.
// @table:decisions id=v4.decisions.turn_window_filter object=ProviderHealth hit=unique
pub const TURN_WINDOW_FILTER_PLA: &[FlagRow<TurnWindowDecision, 3>] = &[
    FlagRow {
        when: [IS, IS, ANY],
        out: TurnWindowDecision::ExcludeOverTurnLimit,
    },
    FlagRow {
        when: [NOT, ANY, IS],
        out: TurnWindowDecision::AllowActiveWindow,
    },
    FlagRow {
        when: [IS, NOT, IS],
        out: TurnWindowDecision::AllowActiveWindow,
    },
    FlagRow {
        when: [NOT, ANY, NOT],
        out: TurnWindowDecision::AllowAllKeys,
    },
    FlagRow {
        when: [IS, NOT, NOT],
        out: TurnWindowDecision::AllowAllKeys,
    },
];

const WINDOW_HEALTH_EVENTS: &[(TurnWindowDecision, ProviderHealthEvent)] = &[
    (
        TurnWindowDecision::ExcludeOverTurnLimit,
        ProviderHealthEvent::TripCooldown,
    ),
    (
        TurnWindowDecision::AllowActiveWindow,
        ProviderHealthEvent::RecordSuccess,
    ),
    (
        TurnWindowDecision::AllowAllKeys,
        ProviderHealthEvent::RecordSuccess,
    ),
];

/// Typed cold policy owning `TURN_WINDOW_FILTER_PLA` and `PROVIDER_HEALTH_TRANSITIONS`.
#[derive(Debug, Clone, Copy)]
pub struct V4TurnWindowColdPolicy {
    pub pla_rows: &'static [FlagRow<TurnWindowDecision, 3>],
    pub transitions: &'static [TransitionRow<
        ProviderHealthState,
        ProviderHealthEvent,
        ProviderHealthAction,
    >],
}

pub const DEFAULT_TURN_WINDOW_POLICY: V4TurnWindowColdPolicy = V4TurnWindowColdPolicy {
    pla_rows: TURN_WINDOW_FILTER_PLA,
    transitions: PROVIDER_HEALTH_TRANSITIONS,
};

impl V4L0FlagPlaPolicy<3> for V4TurnWindowColdPolicy {
    type Decision = TurnWindowDecision;

    fn pla_rows(&self) -> &'static [FlagRow<Self::Decision, 3>] {
        self.pla_rows
    }
}

impl V4L0FsmTransitionPolicy<ProviderHealthState, ProviderHealthEvent, ProviderHealthAction>
    for V4TurnWindowColdPolicy
{
    fn transitions(
        &self,
    ) -> &'static [TransitionRow<ProviderHealthState, ProviderHealthEvent, ProviderHealthAction>]
    {
        self.transitions
    }
}

fn step_decide_turn_window(
    cold: &V4TurnWindowColdPolicy,
    input: TurnWindowInput,
) -> Result<Tagged<TurnWindowDecision, TurnWindowInput>, String> {
    let has_limit = cmp::is_some(&input.turn_limit);
    let limit = input.turn_limit.unwrap_or(u64::MAX);
    let exceeds = logic::and(has_limit, cmp::ge(input.estimated_turns, limit));
    let has_rotation = logic::and(
        cmp::gt(input.rotation_members.len(), 0),
        cmp::gt(input.active_size, 0),
    );
    l0_decide_flag_pla(
        cold,
        Tagged {
            value: [has_limit, exceeds, has_rotation],
            payload: input,
        },
    )
}

fn step_transition_health_for_window(
    cold: &V4TurnWindowColdPolicy,
    verdict: Tagged<TurnWindowDecision, TurnWindowInput>,
) -> Result<Tagged<TurnWindowDecision, TurnWindowInput>, String> {
    l0_lookup_and_step_fsm(cold, WINDOW_HEALTH_EVENTS, verdict)
}

fn slice_active_window(input: &TurnWindowInput) -> Vec<String> {
    let len = input.rotation_members.len();
    let safe_len = mux::mux2(cmp::gt(len, 0), len, 1);
    let safe_period = mux::mux2(cmp::gt(input.period_ms, 0), input.period_ms, 1);
    let eff_size = mux::mux2(
        cmp::lt(input.active_size, len),
        input.active_size,
        len,
    );
    let offset = ((input.now_ms / safe_period) as usize).wrapping_mul(eff_size) % safe_len;
    (0..eff_size)
        .filter_map(|i| input.rotation_members.get((offset + i) % safe_len).cloned())
        .collect()
}

fn step_slice_rotation_window(
    _cold: &V4TurnWindowColdPolicy,
    verdict: Tagged<TurnWindowDecision, TurnWindowInput>,
) -> Result<TurnWindowOutcome, String> {
    let is_window = cmp::eq(verdict.value, TurnWindowDecision::AllowActiveWindow);
    let active_members = mux::mux2_owned(
        is_window,
        slice_active_window(&verdict.payload),
        Vec::new(),
    );
    Ok(TurnWindowOutcome {
        decision: verdict.value,
        active_members,
    })
}

/// Acyclic SESE 3-chip circuit deciding turn-limit exclusion and active key rotation window.
#[appsdk_chip_compiler::compile_chips(typed)]
pub fn v4_router_turn_window_circuit(
) -> impl CompositeChip<V4TurnWindowColdPolicy, TurnWindowInput, TurnWindowOutcome> {
    StaticChain::bind_chips(
        "routecodex.v4.router.turn_window_filter",
        "turn-window-input",
        "turn-window-outcome",
        [
            Chip::new(
                "routecodex.v4.l0.decide_flag_pla",
                "turn-window-input",
                "turn-window-verdict",
                Effect::Pure,
                step_decide_turn_window,
            ),
            Chip::new(
                "routecodex.v4.l0.fsm_transition",
                "turn-window-verdict",
                "turn-window-health-stepped",
                Effect::Pure,
                step_transition_health_for_window,
            ),
            Chip::new(
                "routecodex.v4.router.turn_window_filter",
                "turn-window-health-stepped",
                "turn-window-outcome",
                Effect::Pure,
                step_slice_rotation_window,
            ),
        ],
    )
}

fn count_role_turns(items: &[Value], user_roles: &[&str], assistant_roles: &[&str]) -> u64 {
    let (user_cnt, asst_cnt) = items.iter().fold((0u64, 0u64), |(u, a), item| {
        let role = item.get("role").and_then(Value::as_str).unwrap_or("");
        let kind = item.get("type").and_then(Value::as_str).unwrap_or("");
        let is_user = user_roles
            .iter()
            .fold(false, |acc, r| logic::or(acc, cmp::eq(role, *r)));
        let is_asst_role = assistant_roles
            .iter()
            .fold(false, |acc, r| logic::or(acc, cmp::eq(role, *r)));
        let is_asst_item = logic::or(is_asst_role, cmp::eq(kind, "function_call"));
        (
            u.saturating_add(u64::from(is_user)),
            a.saturating_add(u64::from(is_asst_item)),
        )
    });
    mux::mux2(cmp::gt(user_cnt, asst_cnt), user_cnt, asst_cnt)
}

/// Estimate conversation turn count purely from inbound request body structure.
pub fn estimate_request_turns(entry_protocol: &str, body: &Value) -> u64 {
    let is_responses = cmp::eq(entry_protocol, "openai-responses");
    let is_gemini = cmp::eq(entry_protocol, "gemini-chat");
    let primary_key = mux::mux2(
        is_responses,
        "input",
        mux::mux2(is_gemini, "contents", "messages"),
    );
    let items = body
        .get(primary_key)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let fallback_turns = u64::from(
        body.get(primary_key)
            .and_then(Value::as_str)
            .is_some_and(|s| logic::not(s.trim().is_empty())),
    );
    let array_turns = count_role_turns(items, &["user"], &["assistant", "model"]);
    mux::mux2(cmp::gt(array_turns, 0), array_turns, fallback_turns)
}
