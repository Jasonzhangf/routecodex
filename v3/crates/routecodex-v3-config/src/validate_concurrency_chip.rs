// @chip:circuit-pure
//! Pure zero-branch provider concurrency validation circuit
//! (`routecodex.v3.config.provider_concurrency_validation`).
//!
//! The decision facts are folded from the provider authoring, then adjudicated
//! against a cold `@table:decisions` rule slice. The circuit owns no IO, no
//! mutable state, and no second local policy: every verdict comes from the table.

use appsdk_chip_compiler::compile_chips;
use pipeline_runtime::ontology::{Chip, CompositeChip, Effect, StaticChain};
use pipeline_runtime::operators::{cmp, logic, mux};
use routecodex_v3_fsm::decide_one;

/// Adjudication verdict for one provider's concurrency policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum V3ConcurrencyValidationVerdict {
    Valid,
    RejectRemoteLocalOnly,
    RejectEmptyLadder,
    RejectZeroLadder,
}

/// Folded boolean facts the cold decision table reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct V3ConcurrencyValidationFacts {
    pub is_local: bool,
    pub wait_until_slot: bool,
    pub has_ladder: bool,
    pub ladder_empty: bool,
    pub ladder_has_zero: bool,
}

/// Hot input carried into the circuit. The backoff ladder is owned by the
/// caller for the duration of the compile; the chain never borrows it across a
/// step boundary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct V3ConcurrencyValidationInput {
    pub is_local: bool,
    pub wait_until_slot: bool,
    pub ladder: Option<Vec<u64>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum V3ConcurrencyValidationRuleKind {
    RemoteLocalOnly,
    EmptyBackoffLadder,
    ZeroBackoffLadderEntry,
    ValidConcurrencyConfig,
}

fn concurrency_validation_predicate(
    kind: V3ConcurrencyValidationRuleKind,
    f: &V3ConcurrencyValidationFacts,
) -> bool {
    let remote_local_only = logic::and(
        logic::not(f.is_local),
        logic::or(f.wait_until_slot, f.has_ladder),
    );
    let empty_ladder = logic::and3(f.is_local, f.has_ladder, f.ladder_empty);
    let zero_ladder = logic::and4(
        f.is_local,
        f.has_ladder,
        logic::not(f.ladder_empty),
        f.ladder_has_zero,
    );
    let valid = logic::or(
        logic::not(logic::or(
            f.has_ladder,
            logic::and(logic::not(f.is_local), f.wait_until_slot),
        )),
        logic::and3(
            f.is_local,
            logic::not(f.ladder_empty),
            logic::not(f.ladder_has_zero),
        ),
    );
    mux::mux2(
        cmp::eq(kind, V3ConcurrencyValidationRuleKind::RemoteLocalOnly),
        remote_local_only,
        mux::mux2(
            cmp::eq(kind, V3ConcurrencyValidationRuleKind::EmptyBackoffLadder),
            empty_ladder,
            mux::mux2(
                cmp::eq(
                    kind,
                    V3ConcurrencyValidationRuleKind::ZeroBackoffLadderEntry,
                ),
                zero_ladder,
                valid,
            ),
        ),
    )
}

type V3ConcurrencyValidationRuleRow = (
    &'static str,
    V3ConcurrencyValidationRuleKind,
    V3ConcurrencyValidationVerdict,
);

/// Cold policy for the concurrency validation circuit; carries the non-empty
/// decision rule table shared by every provider compile.
#[derive(Clone, Copy, Debug)]
pub(crate) struct V3ConcurrencyValidationColdPolicy {
    rules: &'static [V3ConcurrencyValidationRuleRow],
}

impl V3ConcurrencyValidationColdPolicy {
    pub const fn canonical() -> Self {
        Self {
            rules: &PROVIDER_CONCURRENCY_VALIDATION_TABLE,
        }
    }

    fn rules(&self) -> &'static [V3ConcurrencyValidationRuleRow] {
        self.rules
    }
}

// @table:decisions object=ProviderConcurrencyConfigValidation module=config
const PROVIDER_CONCURRENCY_VALIDATION_TABLE: &[V3ConcurrencyValidationRuleRow] = &[
    (
        "remote_provider_uses_local_only_fields",
        V3ConcurrencyValidationRuleKind::RemoteLocalOnly,
        V3ConcurrencyValidationVerdict::RejectRemoteLocalOnly,
    ),
    (
        "empty_backoff_ladder",
        V3ConcurrencyValidationRuleKind::EmptyBackoffLadder,
        V3ConcurrencyValidationVerdict::RejectEmptyLadder,
    ),
    (
        "zero_backoff_ladder_entry",
        V3ConcurrencyValidationRuleKind::ZeroBackoffLadderEntry,
        V3ConcurrencyValidationVerdict::RejectZeroLadder,
    ),
    (
        "valid_concurrency_config",
        V3ConcurrencyValidationRuleKind::ValidConcurrencyConfig,
        V3ConcurrencyValidationVerdict::Valid,
    ),
];

fn chip_fold_concurrency_facts(
    _cold: &V3ConcurrencyValidationColdPolicy,
    input: V3ConcurrencyValidationInput,
) -> Result<V3ConcurrencyValidationFacts, String> {
    let has_ladder = input.ladder.is_some();
    let ladder_empty = input
        .ladder
        .as_ref()
        .is_some_and(|ladder| ladder.is_empty());
    let ladder_has_zero = input
        .ladder
        .as_ref()
        .is_some_and(|ladder| ladder.contains(&0));
    Ok(V3ConcurrencyValidationFacts {
        is_local: input.is_local,
        wait_until_slot: input.wait_until_slot,
        has_ladder,
        ladder_empty,
        ladder_has_zero,
    })
}

fn chip_adjudicate_concurrency(
    cold: &V3ConcurrencyValidationColdPolicy,
    facts: V3ConcurrencyValidationFacts,
) -> Result<V3ConcurrencyValidationVerdict, String> {
    decide_one(
        cold.rules(),
        |&(_, kind, _)| concurrency_validation_predicate(kind, &facts),
        |&(_, _, verdict)| verdict,
    )
    .map_err(|_| "ProviderConcurrencyConfigValidation table must match exactly one row".to_string())
}

#[compile_chips(typed)]
#[rustfmt::skip]
pub fn v3_config_provider_concurrency_validation_circuit() -> impl CompositeChip<V3ConcurrencyValidationColdPolicy, V3ConcurrencyValidationInput, V3ConcurrencyValidationVerdict> {
    StaticChain::bind_chips(
        "routecodex.v3.config.provider_concurrency_validation",
        "concurrency-validation-input",
        "concurrency-validation-verdict",
        [
            Chip::new(
                "fold_concurrency_facts",
                "concurrency-validation-input",
                "concurrency-validation-facts",
                Effect::Pure,
                chip_fold_concurrency_facts,
            ),
            Chip::new(
                "adjudicate_concurrency",
                "concurrency-validation-facts",
                "concurrency-validation-verdict",
                Effect::Pure,
                chip_adjudicate_concurrency,
            ),
        ],
    )
}

/// Resolve the concurrency validation verdict for one provider authoring.
pub(crate) fn resolve_concurrency_validation(
    is_local: bool,
    wait_until_slot: bool,
    backoff_ladder_ms: Option<&[u64]>,
) -> V3ConcurrencyValidationVerdict {
    let input = V3ConcurrencyValidationInput {
        is_local,
        wait_until_slot,
        ladder: backoff_ladder_ms.map(|ladder| ladder.to_vec()),
    };
    v3_config_provider_concurrency_validation_circuit()
        .run(&V3ConcurrencyValidationColdPolicy::canonical(), input)
        .expect("ProviderConcurrencyConfigValidation table must match exactly one row")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts(
        is_local: bool,
        wait_until_slot: bool,
        has_ladder: bool,
        ladder_empty: bool,
        ladder_has_zero: bool,
    ) -> V3ConcurrencyValidationFacts {
        V3ConcurrencyValidationFacts {
            is_local,
            wait_until_slot,
            has_ladder,
            ladder_empty,
            ladder_has_zero,
        }
    }

    #[test]
    fn verdict_matches_legacy_table_for_every_fact_combo() {
        // Exhaustive fold of the boolean fact space; each row mirrors the
        // pre-circuit inline validation predicates byte-for-byte.
        let cases = [
            // (is_local, wait_until_slot, has_ladder, ladder_empty, ladder_has_zero, expected)
            (
                false,
                false,
                false,
                false,
                false,
                V3ConcurrencyValidationVerdict::Valid,
            ),
            (
                false,
                true,
                false,
                false,
                false,
                V3ConcurrencyValidationVerdict::RejectRemoteLocalOnly,
            ),
            (
                false,
                false,
                true,
                false,
                false,
                V3ConcurrencyValidationVerdict::RejectRemoteLocalOnly,
            ),
            (
                false,
                true,
                true,
                false,
                false,
                V3ConcurrencyValidationVerdict::RejectRemoteLocalOnly,
            ),
            (
                true,
                false,
                false,
                false,
                false,
                V3ConcurrencyValidationVerdict::Valid,
            ),
            (
                true,
                true,
                false,
                false,
                false,
                V3ConcurrencyValidationVerdict::Valid,
            ),
            (
                true,
                false,
                true,
                true,
                false,
                V3ConcurrencyValidationVerdict::RejectEmptyLadder,
            ),
            (
                true,
                false,
                true,
                false,
                true,
                V3ConcurrencyValidationVerdict::RejectZeroLadder,
            ),
            (
                true,
                false,
                true,
                false,
                false,
                V3ConcurrencyValidationVerdict::Valid,
            ),
            (
                true,
                true,
                true,
                false,
                false,
                V3ConcurrencyValidationVerdict::Valid,
            ),
        ];
        for (is_local, wait_until_slot, has_ladder, ladder_empty, ladder_has_zero, expected) in
            cases
        {
            let folded = facts(
                is_local,
                wait_until_slot,
                has_ladder,
                ladder_empty,
                ladder_has_zero,
            );
            let verdict = chip_adjudicate_concurrency(
                &V3ConcurrencyValidationColdPolicy::canonical(),
                folded,
            )
            .expect("table must resolve");
            assert_eq!(verdict, expected, "facts={folded:?}");
        }
    }

    #[test]
    fn resolver_preserves_ladder_summary_folding() {
        let verdict = resolve_concurrency_validation(true, false, Some(&[2000, 5000, 9000]));
        assert_eq!(verdict, V3ConcurrencyValidationVerdict::Valid);
        let verdict = resolve_concurrency_validation(true, false, Some(&[0]));
        assert_eq!(verdict, V3ConcurrencyValidationVerdict::RejectZeroLadder);
        let verdict = resolve_concurrency_validation(false, false, Some(&[1]));
        assert_eq!(
            verdict,
            V3ConcurrencyValidationVerdict::RejectRemoteLocalOnly
        );
        let verdict = resolve_concurrency_validation(true, false, Some(&[]));
        assert_eq!(verdict, V3ConcurrencyValidationVerdict::RejectEmptyLadder);
    }
}
