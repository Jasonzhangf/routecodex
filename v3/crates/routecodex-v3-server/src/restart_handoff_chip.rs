// @chip:circuit-pure
//! Pure zero-branch restart handoff frame-sequence classification circuit
//! (`routecodex.v3.server.handoff_sequence`) driven by `@table:decisions`
//! rows and AppSDK combinational operators (`cmp`, `logic`, `lut`).
//!
//! The circuit owns the discrete sequence verdict: an equal sequence number is
//! a new frame that advances the cursor; a lower number is a duplicate; a
//! higher number is out of order. Cursor mutation, lease locking and transport
//! write-back stay in the thin IO shell in `restart_handoff.rs`.

use appsdk_chip_compiler::compile_chips;
use pipeline_runtime::ontology::{Chip, CompositeChip, Effect, StaticChain};
use pipeline_runtime::operators::{cmp, logic};
use routecodex_v3_config::table_fsm::decide_one;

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
}
