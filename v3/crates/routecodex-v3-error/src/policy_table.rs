//! Err03 local effects and Err04/05 successor decisions share Err02's flow.
pub mod session;
pub(crate) mod terminal;

use super::{error_table::Flow, V3Error05ExecutionAction as Action};
use routecodex_v3_fsm::decide_one as decide;

#[derive(Clone)]
pub(crate) struct ActionRule {
    action: Action,
    pub terminal: bool,
    pub label: &'static str,
}

impl ActionRule {
    const fn new(action: Action, terminal: bool, label: &'static str) -> Self {
        Self {
            action,
            terminal,
            label,
        }
    }
}

// @table:decisions object=ErrorExecutionAction module=error
#[rustfmt::skip]
const ACTIONS: &[ActionRule] = &[
    ActionRule::new(Action::ReevaluateTarget, false, "target_recovery_pending"),
    ActionRule::new(Action::Reselect, false, "target_local_reselect"),
    ActionRule::new(Action::ProjectTerminal, true, "project_client_error"),
    ActionRule::new(Action::RejectNonProviderError, true, "project_client_error"),
    ActionRule::new(Action::ClientDisconnected, true, "project_client_disconnect"),
];

pub(crate) fn action_rule(action: &Action) -> ActionRule {
    decide(ACTIONS, |row| &row.action == action, Clone::clone).expect("invalid Err05 action")
}

pub(crate) struct LocalRule {
    flow: Flow,
    has_route: bool,
    pub retry: bool,
    pub effect: &'static str,
}

impl LocalRule {
    const fn new(flow: Flow, has_route: bool, effect: &'static str, retry: bool) -> Self {
        Self {
            flow,
            has_route,
            retry,
            effect,
        }
    }
}

// @table:decisions object=ErrorLocalAction module=error
#[rustfmt::skip]
const LOCAL: &[LocalRule] = &[
    LocalRule::new(Flow::Candidate, true, "target_local_reselect", true),
    LocalRule::new(Flow::Candidate, false, "target_pool_exhausted", false),
    LocalRule::new(Flow::Reject, true, "project_client_error", false),
    LocalRule::new(Flow::Reject, false, "target_pool_exhausted", false),
    LocalRule::new(Flow::Compat, true, "project_client_error", false),
    LocalRule::new(Flow::Compat, false, "target_pool_exhausted", false),
    LocalRule::new(Flow::Disconnect, true, "health_neutral_client_disconnect", false),
    LocalRule::new(Flow::Disconnect, false, "health_neutral_client_disconnect", false),
];

// @table:decisions object=ErrorScopedHealth module=error
const HEALTH: &[((bool, bool), bool)] = &[
    ((false, false), false),
    ((false, true), false),
    ((true, false), false),
    ((true, true), true),
];

pub(crate) fn local(
    flow: Flow,
    has_route: bool,
    health_if_scoped: bool,
    scoped: bool,
) -> (bool, &'static str, bool) {
    let health = decide(
        HEALTH,
        |row| row.0 == (health_if_scoped, scoped),
        |row| row.1,
    )
    .expect("invalid Err03 health effect");
    decide(
        LOCAL,
        |row| row.flow == flow && row.has_route == has_route,
        |row| (row.retry, row.effect, health),
    )
    .expect("invalid Err03 local action")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DecisionRule {
    flow: Flow,
    route: Option<bool>,
    default_pool: Option<bool>,
    pending: Option<bool>,
    pub exhausted: bool,
    pub action: Action,
}

impl DecisionRule {
    const fn new(
        flow: Flow,
        (route, default_pool, pending): (Option<bool>, Option<bool>, Option<bool>),
        action: Action,
        exhausted: bool,
    ) -> Self {
        Self {
            flow,
            route,
            default_pool,
            pending,
            exhausted,
            action,
        }
    }
}

// @table:decisions object=ErrorSuccessor module=error
#[rustfmt::skip]
pub(crate) const DECISIONS: &[DecisionRule] = &[
    DecisionRule::new(Flow::Candidate, (None, None, Some(true)), Action::ReevaluateTarget, false),
    DecisionRule::new(Flow::Candidate, (Some(true), None, Some(false)), Action::Reselect, false),
    DecisionRule::new(Flow::Candidate, (Some(false), Some(true), Some(false)), Action::Reselect, false),
    DecisionRule::new(Flow::Candidate, (Some(false), Some(false), Some(false)), Action::ProjectTerminal, true),
    DecisionRule::new(Flow::Disconnect, (None, None, None), Action::ClientDisconnected, true),
    DecisionRule::new(Flow::Compat, (None, None, None), Action::RejectNonProviderError, false),
    DecisionRule::new(Flow::Reject, (None, None, None), Action::RejectNonProviderError, true),
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Successor {
    pub action: Action,
    pub exhausted: bool,
    terminal: bool,
}

/// Private receipt for the public, mutable Err04/05 projections. Bind only the
/// source identity and availability facts, never the provider body or message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Authorization {
    pub plan: Successor,
    source: SourceIdentity,
    remaining: usize,
    default_pool: bool,
    pending: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SourceIdentity {
    source_kind: super::V3ErrorSourceKind,
    internal: Option<(&'static str, super::V3InternalErrorLane, &'static str)>,
    external: Option<(super::V3ExternalErrorKind, Option<u16>)>,
}

impl From<&super::V3Error01SourceRaised> for SourceIdentity {
    fn from(source: &super::V3Error01SourceRaised) -> Self {
        Self {
            source_kind: source.source_kind,
            internal: source
                .internal_error
                .as_ref()
                .map(|e| (e.internal_code, e.lane, e.node_id)),
            external: source
                .external_error
                .as_ref()
                .map(|e| (e.kind.clone(), e.status)),
        }
    }
}

impl Authorization {
    pub fn issue(
        classified: &super::V3Error02Classified,
        remaining: usize,
        default_pool: bool,
        pending: bool,
    ) -> Self {
        Self {
            plan: decision(
                DECISIONS,
                classified.flow,
                remaining > 0,
                default_pool,
                pending,
            ),
            source: SourceIdentity::from(&classified.source),
            remaining,
            default_pool,
            pending,
        }
    }

    pub fn proves_terminal(&self, submitted: &super::V3Error05ExecutionDecision) -> bool {
        let exhaustion = &submitted.exhaustion;
        let source = &exhaustion.local_action.classified.source;
        self.plan.terminal
            && self.plan.action == submitted.action
            && self.plan.exhausted == exhaustion.target_exhausted
            && self.remaining == exhaustion.route_pool_remaining_after_exclusion
            && self.default_pool == exhaustion.default_pool_available
            && self.pending == exhaustion.target_recovery_pending
            && self.source == SourceIdentity::from(source)
    }
}

pub(crate) fn decision(
    rows: &[DecisionRule],
    flow: Flow,
    route: bool,
    default_pool: bool,
    pending: bool,
) -> Successor {
    let (action, exhausted) = decide(
        rows,
        |row| {
            row.flow == flow
                && row.route.is_none_or(|expected| expected == route)
                && row
                    .default_pool
                    .is_none_or(|expected| expected == default_pool)
                && row.pending.is_none_or(|expected| expected == pending)
        },
        |row| (row.action.clone(), row.exhausted),
    )
    .expect("invalid Err04/05 successor rule");
    Successor {
        terminal: action_rule(&action).terminal,
        action,
        exhausted,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_successor_for_each_input_and_only_the_edited_row_changes_behavior() {
        let mut changed = DECISIONS.to_vec();
        let default_only = decision(DECISIONS, Flow::Candidate, false, true, false);
        assert_eq!(default_only.action, Action::Reselect);
        let index = routecodex_v3_fsm::position(DECISIONS, |row| {
            row.flow == Flow::Candidate
                && row.route == Some(false)
                && row.default_pool == Some(true)
        })
        .unwrap();
        changed[index].action = Action::ReevaluateTarget;
        let mut differences = vec![];
        for flow in [
            Flow::Candidate,
            Flow::Reject,
            Flow::Compat,
            Flow::Disconnect,
        ] {
            for route in [false, true] {
                local(flow, route, false, false);
                for default in [false, true] {
                    for pending in [false, true] {
                        let before = decision(DECISIONS, flow, route, default, pending);
                        let after = decision(&changed, flow, route, default, pending);
                        if before != after {
                            differences.push((flow, route, default, pending, after.action.clone()));
                        }
                    }
                }
            }
        }
        assert_eq!(
            differences,
            [(
                Flow::Candidate,
                false,
                true,
                false,
                Action::ReevaluateTarget
            )]
        );
    }
}
