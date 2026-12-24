// @chip:circuit-pure
//! Pure zero-branch restart handoff classification circuits:
//! - `routecodex.v3.server.handoff_sequence`: frame sequence classification
//! - `routecodex.v3.server.handoff_closeout`: front closeout transition
//!
//! Both are driven by table rows and AppSDK combinational operators (`cmp`,
//! `logic`, `mux`). Cursor mutation, lease locking and transport write-back stay
//! in the thin IO shell in `restart_handoff.rs`.

use appsdk_chip_compiler::compile_chips;
use pipeline_runtime::ontology::{Chip, CompositeChip, Effect, StaticChain};
use pipeline_runtime::operators::{cmp, logic, mux};
use routecodex_v3_config::table_fsm::decide_one;

use crate::restart_handoff::V3FrontCloseoutState;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum V3SequenceDecision {
    New,
    Duplicate,
    OutOfOrder,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct V3SequenceFacts {
    pub next: u64,
    pub sequence: u64,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct V3SequenceFlags {
    equal: bool,
    lower: bool,
    higher: bool,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct V3SequenceOutput {
    pub decision: V3SequenceDecision,
    pub advance: bool,
}

/// One sequence verdict row: `(equal, lower, higher, decision, advance)`.
pub(crate) type V3SequenceRow = (bool, bool, bool, V3SequenceDecision, bool);

// @table:decisions object=FrontFrameSequenceDecision module=server
pub(crate) const DEFAULT_SEQUENCE_ROWS: &[V3SequenceRow] = &[
    (true, false, false, V3SequenceDecision::New, true),
    (false, true, false, V3SequenceDecision::Duplicate, false),
    (false, false, true, V3SequenceDecision::OutOfOrder, false),
];

#[derive(Debug, Clone, Copy)]
pub(crate) struct V3SequenceColdPolicy {
    pub sequence_rows: &'static [V3SequenceRow],
}

pub(crate) const DEFAULT_SEQUENCE_COLD_POLICY: V3SequenceColdPolicy = V3SequenceColdPolicy {
    sequence_rows: DEFAULT_SEQUENCE_ROWS,
};

const _: () = assert!(std::mem::size_of::<V3SequenceFacts>() <= 128);
const _: () = assert!(std::mem::size_of::<V3SequenceFlags>() <= 128);
const _: () = assert!(std::mem::size_of::<V3SequenceOutput>() <= 128);

fn chip_sequence_compare(
    _cold: &V3SequenceColdPolicy,
    facts: V3SequenceFacts,
) -> Result<V3SequenceFlags, String> {
    let equal = cmp::eq(facts.next, facts.sequence);
    let lower = cmp::lt(facts.sequence, facts.next);
    let higher = cmp::gt(facts.sequence, facts.next);
    Ok(V3SequenceFlags {
        equal,
        lower,
        higher,
    })
}

fn chip_sequence_decide(
    cold: &V3SequenceColdPolicy,
    flags: V3SequenceFlags,
) -> Result<V3SequenceOutput, String> {
    let (decision, advance) = decide_one(
        cold.sequence_rows,
        |(equal, lower, higher, _, _)| {
            logic::and3(
                cmp::eq(*equal, flags.equal),
                cmp::eq(*lower, flags.lower),
                cmp::eq(*higher, flags.higher),
            )
        },
        |(_, _, _, decision, advance)| (*decision, *advance),
    )
    .map_err(|_| "Front frame sequence decision table ambiguous or incomplete".to_string())?;
    Ok(V3SequenceOutput { decision, advance })
}

#[compile_chips(typed)]
pub(crate) fn v3_server_handoff_sequence_circuit(
) -> impl CompositeChip<V3SequenceColdPolicy, V3SequenceFacts, V3SequenceOutput> {
    StaticChain::bind_chips(
        "routecodex.v3.server.handoff_sequence",
        "sequence-facts",
        "sequence-output",
        [
            Chip::new(
                "compare_sequence",
                "sequence-facts",
                "sequence-flags",
                Effect::Pure,
                chip_sequence_compare,
            ),
            Chip::new(
                "decide_sequence",
                "sequence-flags",
                "sequence-output",
                Effect::Pure,
                chip_sequence_decide,
            ),
        ],
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum V3FrontCloseoutOp {
    SendFrame,
    SendTerminal,
    Close,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FrontCloseoutTableState {
    Open,
    TerminalSent,
    ClosedOut,
}

const FRONT_CLOSEOUT_STATE_ROWS: &[(V3FrontCloseoutState, FrontCloseoutTableState)] = &[
    (V3FrontCloseoutState::Open, FrontCloseoutTableState::Open),
    (
        V3FrontCloseoutState::TerminalSent,
        FrontCloseoutTableState::TerminalSent,
    ),
    (
        V3FrontCloseoutState::Closed,
        FrontCloseoutTableState::ClosedOut,
    ),
];

fn closeout_to_table_state(state: V3FrontCloseoutState) -> FrontCloseoutTableState {
    routecodex_v3_config::table_fsm::select(FRONT_CLOSEOUT_STATE_ROWS, |row| row.0 == state)
        .map_or(FrontCloseoutTableState::Open, |row| row.1)
}

fn closeout_from_table_state(state: FrontCloseoutTableState) -> Option<V3FrontCloseoutState> {
    routecodex_v3_config::table_fsm::select(FRONT_CLOSEOUT_STATE_ROWS, |row| row.1 == state)
        .map(|row| row.0)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct V3FrontCloseoutTransitionRow {
    from: FrontCloseoutTableState,
    op: V3FrontCloseoutOp,
    guard: &'static str,
    to: FrontCloseoutTableState,
    emit: &'static str,
}

// @table:transitions object=FrontCloseoutState module=server initial=Open terminal=ClosedOut
pub(crate) const FRONT_CLOSEOUT_TRANSITIONS: &[V3FrontCloseoutTransitionRow] = &[
    V3FrontCloseoutTransitionRow {
        from: FrontCloseoutTableState::Open,
        op: V3FrontCloseoutOp::SendFrame,
        guard: "open_only",
        to: FrontCloseoutTableState::Open,
        emit: "front.closeout.frame_sent",
    },
    V3FrontCloseoutTransitionRow {
        from: FrontCloseoutTableState::Open,
        op: V3FrontCloseoutOp::SendTerminal,
        guard: "open_only",
        to: FrontCloseoutTableState::TerminalSent,
        emit: "front.closeout.terminal_sent",
    },
    V3FrontCloseoutTransitionRow {
        from: FrontCloseoutTableState::Open,
        op: V3FrontCloseoutOp::Close,
        guard: "always",
        to: FrontCloseoutTableState::ClosedOut,
        emit: "front.closeout.closed",
    },
    V3FrontCloseoutTransitionRow {
        from: FrontCloseoutTableState::TerminalSent,
        op: V3FrontCloseoutOp::Close,
        guard: "always",
        to: FrontCloseoutTableState::ClosedOut,
        emit: "front.closeout.closed",
    },
    V3FrontCloseoutTransitionRow {
        from: FrontCloseoutTableState::ClosedOut,
        op: V3FrontCloseoutOp::Close,
        guard: "always",
        to: FrontCloseoutTableState::ClosedOut,
        emit: "front.closeout.closed",
    },
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct V3FrontCloseoutFacts {
    pub state: V3FrontCloseoutState,
    pub op: V3FrontCloseoutOp,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct V3FrontCloseoutDecision {
    pub next_state: V3FrontCloseoutState,
    pub emit: &'static str,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct V3FrontCloseoutColdPolicy {
    pub transitions: &'static [V3FrontCloseoutTransitionRow],
}

pub(crate) const DEFAULT_FRONT_CLOSEOUT_COLD_POLICY: V3FrontCloseoutColdPolicy =
    V3FrontCloseoutColdPolicy {
        transitions: FRONT_CLOSEOUT_TRANSITIONS,
    };

const _: () = assert!(std::mem::size_of::<V3FrontCloseoutFacts>() <= 128);
const _: () = assert!(std::mem::size_of::<V3FrontCloseoutDecision>() <= 128);

fn chip_closeout_resolve(
    cold: &V3FrontCloseoutColdPolicy,
    facts: V3FrontCloseoutFacts,
) -> Result<V3FrontCloseoutDecision, String> {
    let table_state = closeout_to_table_state(facts.state);
    let row = decide_one(
        cold.transitions,
        |row| logic::and(cmp::eq(row.from, table_state), cmp::eq(row.op, facts.op)),
        |row| *row,
    )
    .map_err(|_| closeout_rejection_message(facts.op))?;
    let next_state = closeout_from_table_state(row.to)
        .ok_or_else(|| "front closeout transition table has no target state".to_string())?;
    Ok(V3FrontCloseoutDecision {
        next_state,
        emit: row.emit,
    })
}

fn chip_closeout_project(
    _cold: &V3FrontCloseoutColdPolicy,
    decision: V3FrontCloseoutDecision,
) -> Result<V3FrontCloseoutState, String> {
    Ok(decision.next_state)
}

fn closeout_rejection_message(op: V3FrontCloseoutOp) -> String {
    mux::mux2(
        cmp::eq(op, V3FrontCloseoutOp::SendFrame),
        "stable front request is already closed out",
        "stable front terminal closeout already committed",
    )
    .to_owned()
}

#[compile_chips(typed)]
pub(crate) fn v3_server_handoff_closeout_circuit(
) -> impl CompositeChip<V3FrontCloseoutColdPolicy, V3FrontCloseoutFacts, V3FrontCloseoutState> {
    StaticChain::bind_chips(
        "routecodex.v3.server.handoff_closeout",
        "closeout-facts",
        "closeout-next-state",
        [
            Chip::new(
                "resolve_closeout_transition",
                "closeout-facts",
                "closeout-decision",
                Effect::Pure,
                chip_closeout_resolve,
            ),
            Chip::new(
                "project_closeout_state",
                "closeout-decision",
                "closeout-next-state",
                Effect::Pure,
                chip_closeout_project,
            ),
        ],
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(next: u64, sequence: u64) -> V3SequenceOutput {
        v3_server_handoff_sequence_circuit()
            .run(
                &DEFAULT_SEQUENCE_COLD_POLICY,
                V3SequenceFacts { next, sequence },
            )
            .expect("sequence circuit must resolve")
    }

    #[test]
    fn equal_sequence_is_new_and_advances() {
        let output = run(0, 0);
        assert_eq!(output.decision, V3SequenceDecision::New);
        assert!(output.advance);
    }

    #[test]
    fn lower_sequence_is_duplicate() {
        let output = run(1, 0);
        assert_eq!(output.decision, V3SequenceDecision::Duplicate);
        assert!(!output.advance);
    }

    #[test]
    fn higher_sequence_is_out_of_order() {
        let output = run(1, 2);
        assert_eq!(output.decision, V3SequenceDecision::OutOfOrder);
        assert!(!output.advance);
    }

    fn run_closeout(
        state: V3FrontCloseoutState,
        op: V3FrontCloseoutOp,
    ) -> Result<V3FrontCloseoutState, String> {
        v3_server_handoff_closeout_circuit().run(
            &DEFAULT_FRONT_CLOSEOUT_COLD_POLICY,
            V3FrontCloseoutFacts { state, op },
        )
    }

    #[test]
    fn closeout_transition_table_drives_next_state() {
        assert_eq!(
            run_closeout(V3FrontCloseoutState::Open, V3FrontCloseoutOp::SendTerminal),
            Ok(V3FrontCloseoutState::TerminalSent)
        );
        assert_eq!(
            run_closeout(V3FrontCloseoutState::Closed, V3FrontCloseoutOp::Close),
            Ok(V3FrontCloseoutState::Closed)
        );
        assert_eq!(
            run_closeout(
                V3FrontCloseoutState::TerminalSent,
                V3FrontCloseoutOp::SendFrame
            )
            .unwrap_err(),
            "stable front request is already closed out"
        );
        assert_eq!(
            run_closeout(
                V3FrontCloseoutState::TerminalSent,
                V3FrontCloseoutOp::SendTerminal
            )
            .unwrap_err(),
            "stable front terminal closeout already committed"
        );
    }
}
