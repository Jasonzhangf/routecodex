// @chip:circuit-pure
//! Pure zero-branch previous-release exec handoff circuit (`routecodex.v3.lifecycle.exec_handoff`)
//! backed by `@table:decisions` PLA/rule tables, shared `L0` chip
//! `routecodex.v3.l0.decide_flag_pla`, and AppSDK combinational operators
//! (`cmp`, `logic`, `lut`, `mux`).

use appsdk_chip_compiler::compile_chips;
use pipeline_runtime::ontology::{Chip, Effect, StaticChain};
use pipeline_runtime::operators::{cmp, logic, lut, mux};
use routecodex_v3_fsm::decide_one;
use routecodex_v3_fsm::l0_chips::{l0_decide_flag_pla, V3L0FlagPlaPolicy, V3L0FlagPlaRow};
use std::ops::ControlFlow;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct V3ExecHandoffColdPolicy {
    pub expected_schema_version: u16,
    pub live_exec: bool,
    pub envelope_rows: &'static [V3ExecHandoffEnvelopeRuleRow],
    pub ownership_rows: &'static [V3ExecHandoffOwnershipRuleRow],
    pub normalization_pla_rows: &'static [V3L0FlagPlaRow<V3ExecHandoffNormalizationPla>],
}

impl V3ExecHandoffColdPolicy {
    pub(crate) fn new(expected_schema_version: u16, live_exec: bool) -> Self {
        Self {
            expected_schema_version,
            live_exec,
            envelope_rows: DEFAULT_EXEC_HANDOFF_ENVELOPE_ROWS,
            ownership_rows: DEFAULT_EXEC_HANDOFF_OWNERSHIP_ROWS,
            normalization_pla_rows: DEFAULT_EXEC_HANDOFF_NORMALIZATION_PLA_ROWS,
        }
    }
}

#[allow(clippy::enum_variant_names)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum V3ExecHandoffChainState {
    EnvelopeCheck {
        transfer_schema: u16,
        previous_schema: u16,
        pid_schema: u16,
        target_matches: bool,
        distinct_valid_id: bool,
        pid_identity_valid: bool,
        listeners_exact_match: bool,
        process_facts: Option<V3ExecHandoffProcessFacts>,
    },
    ProcessOwnershipCheck(V3ExecHandoffProcessFacts),
    CheckpointPlacementCheck(V3ExecHandoffPlacementFacts),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct V3ExecHandoffProcessFacts {
    pub right_process: bool,
    pub previous_records_match: bool,
    pub status_is_starting: bool,
    pub stale_control_absent: bool,
    pub target_records_consistent: bool,
    pub placement: Option<V3ExecHandoffPlacementFacts>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct V3ExecHandoffPlacementFacts {
    pub front_in_previous: bool,
    pub provider_in_previous: bool,
    pub front_already_at_target: bool,
    pub existing_front_valid: bool,
    pub pid_cache_exists: bool,
    pub pid_cache_authorized: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum V3ExecHandoffDecision {
    EnvelopeAccepted,
    ProcessOwnershipAccepted,
    RejectIdentity(&'static str),
    CommitNormalization {
        rename_front_to_target: bool,
        write_target_instance: bool,
        write_successor_pid_cache: bool,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum V3ExecHandoffEnvelopePla {
    PassThrough,
    RejectIdentity,
    ContinueOwnership,
    AcceptEnvelope,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum V3ExecHandoffOwnershipPla {
    PassThrough,
    RejectIdentity,
    ContinuePlacement,
    AcceptProcessOwnership,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum V3ExecHandoffNormalizationPla {
    InvalidStepOrder,
    RejectHandoffExists,
    RejectFrontIdentity,
    RejectPidCache,
    CommitNormalization,
}

type V3ExecHandoffEnvelopeRuleRow = (
    Option<bool>,
    Option<bool>,
    Option<bool>,
    Option<bool>,
    V3ExecHandoffEnvelopePla,
);

type V3ExecHandoffOwnershipRuleRow = (
    Option<bool>,
    Option<bool>,
    Option<bool>,
    V3ExecHandoffOwnershipPla,
);

// @table:decisions object=ExecHandoffEnvelope module=lifecycle
#[rustfmt::skip]
const DEFAULT_EXEC_HANDOFF_ENVELOPE_ROWS: &[V3ExecHandoffEnvelopeRuleRow] = &[
    (Some(false), None,         None,         None,        V3ExecHandoffEnvelopePla::PassThrough),
    (Some(true),  Some(false), None,         None,        V3ExecHandoffEnvelopePla::RejectIdentity),
    (Some(true),  Some(true),  Some(false),  None,        V3ExecHandoffEnvelopePla::RejectIdentity),
    (Some(true),  Some(true),  Some(true),   Some(true),  V3ExecHandoffEnvelopePla::ContinueOwnership),
    (Some(true),  Some(true),  Some(true),   Some(false), V3ExecHandoffEnvelopePla::AcceptEnvelope),
];

// @table:decisions object=ExecHandoffOwnership module=lifecycle
#[rustfmt::skip]
const DEFAULT_EXEC_HANDOFF_OWNERSHIP_ROWS: &[V3ExecHandoffOwnershipRuleRow] = &[
    (Some(false), None,        None,        V3ExecHandoffOwnershipPla::PassThrough),
    (Some(true),  Some(false), None,        V3ExecHandoffOwnershipPla::RejectIdentity),
    (Some(true),  Some(true),  Some(true),  V3ExecHandoffOwnershipPla::ContinuePlacement),
    (Some(true),  Some(true),  Some(false), V3ExecHandoffOwnershipPla::AcceptProcessOwnership),
];

// @table:decisions object=ExecHandoffNormalization module=lifecycle
#[rustfmt::skip]
const DEFAULT_EXEC_HANDOFF_NORMALIZATION_PLA_ROWS:
    &[V3L0FlagPlaRow<V3ExecHandoffNormalizationPla>] = &[
    (&[Some(false), None,        None,         None       ], V3ExecHandoffNormalizationPla::InvalidStepOrder),
    (&[Some(true),  Some(true),  None,         None       ], V3ExecHandoffNormalizationPla::RejectHandoffExists),
    (&[Some(true),  Some(false), Some(true),   None       ], V3ExecHandoffNormalizationPla::RejectFrontIdentity),
    (&[Some(true),  Some(false), Some(false),  Some(true) ], V3ExecHandoffNormalizationPla::RejectPidCache),
    (&[Some(true),  Some(false), Some(false),  Some(false)], V3ExecHandoffNormalizationPla::CommitNormalization),
];

type HandoffStepResult =
    Result<ControlFlow<V3ExecHandoffDecision, V3ExecHandoffChainState>, String>;
type NormalizationInput = (V3ExecHandoffChainState, bool);

fn project_envelope_pass_through(state: V3ExecHandoffChainState) -> HandoffStepResult {
    Ok(ControlFlow::Continue(state))
}

fn project_envelope_reject_identity(_state: V3ExecHandoffChainState) -> HandoffStepResult {
    Ok(ControlFlow::Break(V3ExecHandoffDecision::RejectIdentity(
        "invalid previous-release transfer",
    )))
}

fn project_envelope_continue_ownership(state: V3ExecHandoffChainState) -> HandoffStepResult {
    let V3ExecHandoffChainState::EnvelopeCheck { process_facts, .. } = state else {
        return Err("V3_EXEC_HANDOFF_ENVELOPE_STATE_MISMATCH".into());
    };
    Ok(ControlFlow::Continue(
        V3ExecHandoffChainState::ProcessOwnershipCheck(process_facts.unwrap_or_default()),
    ))
}

fn project_envelope_accept(_state: V3ExecHandoffChainState) -> HandoffStepResult {
    Ok(ControlFlow::Break(V3ExecHandoffDecision::EnvelopeAccepted))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ExecHandoffEnvelopeProjectorKind {
    PassThrough,
    RejectIdentity,
    ContinueOwnership,
    AcceptEnvelope,
}

// @table:decisions object=ExecHandoffEnvelopeProjection module=lifecycle
const ENVELOPE_PROJECTORS: &[(V3ExecHandoffEnvelopePla, ExecHandoffEnvelopeProjectorKind)] = &[
    (
        V3ExecHandoffEnvelopePla::PassThrough,
        ExecHandoffEnvelopeProjectorKind::PassThrough,
    ),
    (
        V3ExecHandoffEnvelopePla::RejectIdentity,
        ExecHandoffEnvelopeProjectorKind::RejectIdentity,
    ),
    (
        V3ExecHandoffEnvelopePla::ContinueOwnership,
        ExecHandoffEnvelopeProjectorKind::ContinueOwnership,
    ),
    (
        V3ExecHandoffEnvelopePla::AcceptEnvelope,
        ExecHandoffEnvelopeProjectorKind::AcceptEnvelope,
    ),
];

fn project_exec_handoff_envelope(
    kind: ExecHandoffEnvelopeProjectorKind,
    state: V3ExecHandoffChainState,
) -> HandoffStepResult {
    mux::mux2_lazy(
        cmp::eq(kind, ExecHandoffEnvelopeProjectorKind::PassThrough),
        (),
        |_| project_envelope_pass_through(state),
        |_| {
            mux::mux2_lazy(
                cmp::eq(kind, ExecHandoffEnvelopeProjectorKind::RejectIdentity),
                (),
                |_| project_envelope_reject_identity(state),
                |_| {
                    mux::mux2_lazy(
                        cmp::eq(kind, ExecHandoffEnvelopeProjectorKind::ContinueOwnership),
                        (),
                        |_| project_envelope_continue_ownership(state),
                        |_| project_envelope_accept(state),
                    )
                },
            )
        },
    )
}

fn project_ownership_pass_through(state: V3ExecHandoffChainState) -> HandoffStepResult {
    Ok(ControlFlow::Continue(state))
}

fn project_ownership_reject_identity(_state: V3ExecHandoffChainState) -> HandoffStepResult {
    Ok(ControlFlow::Break(V3ExecHandoffDecision::RejectIdentity(
        "previous-release exec transfer does not match the exact replacement process",
    )))
}

fn project_ownership_continue_placement(state: V3ExecHandoffChainState) -> HandoffStepResult {
    let V3ExecHandoffChainState::ProcessOwnershipCheck(facts) = state else {
        return Err("V3_EXEC_HANDOFF_OWNERSHIP_STATE_MISMATCH".into());
    };
    Ok(ControlFlow::Continue(
        V3ExecHandoffChainState::CheckpointPlacementCheck(facts.placement.unwrap_or_default()),
    ))
}

fn project_ownership_accept(_state: V3ExecHandoffChainState) -> HandoffStepResult {
    Ok(ControlFlow::Break(
        V3ExecHandoffDecision::ProcessOwnershipAccepted,
    ))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ExecHandoffOwnershipProjectorKind {
    PassThrough,
    RejectIdentity,
    ContinuePlacement,
    AcceptProcessOwnership,
}

// @table:decisions object=ExecHandoffOwnershipProjection module=lifecycle
const OWNERSHIP_PROJECTORS: &[(V3ExecHandoffOwnershipPla, ExecHandoffOwnershipProjectorKind)] = &[
    (
        V3ExecHandoffOwnershipPla::PassThrough,
        ExecHandoffOwnershipProjectorKind::PassThrough,
    ),
    (
        V3ExecHandoffOwnershipPla::RejectIdentity,
        ExecHandoffOwnershipProjectorKind::RejectIdentity,
    ),
    (
        V3ExecHandoffOwnershipPla::ContinuePlacement,
        ExecHandoffOwnershipProjectorKind::ContinuePlacement,
    ),
    (
        V3ExecHandoffOwnershipPla::AcceptProcessOwnership,
        ExecHandoffOwnershipProjectorKind::AcceptProcessOwnership,
    ),
];

fn project_exec_handoff_ownership(
    kind: ExecHandoffOwnershipProjectorKind,
    state: V3ExecHandoffChainState,
) -> HandoffStepResult {
    mux::mux2_lazy(
        cmp::eq(kind, ExecHandoffOwnershipProjectorKind::PassThrough),
        (),
        |_| project_ownership_pass_through(state),
        |_| {
            mux::mux2_lazy(
                cmp::eq(kind, ExecHandoffOwnershipProjectorKind::RejectIdentity),
                (),
                |_| project_ownership_reject_identity(state),
                |_| {
                    mux::mux2_lazy(
                        cmp::eq(kind, ExecHandoffOwnershipProjectorKind::ContinuePlacement),
                        (),
                        |_| project_ownership_continue_placement(state),
                        |_| project_ownership_accept(state),
                    )
                },
            )
        },
    )
}

fn project_normalization_invalid(_: NormalizationInput) -> HandoffStepResult {
    Err("V3_EXEC_HANDOFF_INVALID_STEP_ORDER".into())
}

fn project_normalization_handoff_exists(_input: NormalizationInput) -> HandoffStepResult {
    Ok(ControlFlow::Break(V3ExecHandoffDecision::RejectIdentity(
        "previous-release target handoff already exists",
    )))
}

fn project_normalization_front_identity(_input: NormalizationInput) -> HandoffStepResult {
    Ok(ControlFlow::Break(V3ExecHandoffDecision::RejectIdentity(
        "previous-release front identity differs",
    )))
}

fn project_normalization_pid_cache(_input: NormalizationInput) -> HandoffStepResult {
    Ok(ControlFlow::Break(V3ExecHandoffDecision::RejectIdentity(
        "previous-release target PID cache differs",
    )))
}

fn project_normalization_commit((state, live_exec): NormalizationInput) -> HandoffStepResult {
    let V3ExecHandoffChainState::CheckpointPlacementCheck(placement) = state else {
        return Err("V3_EXEC_HANDOFF_PLACEMENT_STATE_MISMATCH".into());
    };
    Ok(ControlFlow::Break(
        V3ExecHandoffDecision::CommitNormalization {
            rename_front_to_target: logic::not(placement.front_already_at_target),
            write_target_instance: logic::not(live_exec),
            write_successor_pid_cache: logic::and(
                logic::not(live_exec),
                logic::not(placement.pid_cache_exists),
            ),
        },
    ))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ExecHandoffNormalizationProjectorKind {
    InvalidStepOrder,
    RejectHandoffExists,
    RejectFrontIdentity,
    RejectPidCache,
    CommitNormalization,
}

// @table:decisions object=ExecHandoffNormalizationProjection module=lifecycle
const NORMALIZATION_PROJECTORS: &[(
    V3ExecHandoffNormalizationPla,
    ExecHandoffNormalizationProjectorKind,
)] = &[
    (
        V3ExecHandoffNormalizationPla::InvalidStepOrder,
        ExecHandoffNormalizationProjectorKind::InvalidStepOrder,
    ),
    (
        V3ExecHandoffNormalizationPla::RejectHandoffExists,
        ExecHandoffNormalizationProjectorKind::RejectHandoffExists,
    ),
    (
        V3ExecHandoffNormalizationPla::RejectFrontIdentity,
        ExecHandoffNormalizationProjectorKind::RejectFrontIdentity,
    ),
    (
        V3ExecHandoffNormalizationPla::RejectPidCache,
        ExecHandoffNormalizationProjectorKind::RejectPidCache,
    ),
    (
        V3ExecHandoffNormalizationPla::CommitNormalization,
        ExecHandoffNormalizationProjectorKind::CommitNormalization,
    ),
];

fn project_exec_handoff_normalization(
    kind: ExecHandoffNormalizationProjectorKind,
    input: NormalizationInput,
) -> HandoffStepResult {
    mux::mux2_lazy(
        cmp::eq(
            kind,
            ExecHandoffNormalizationProjectorKind::InvalidStepOrder,
        ),
        (),
        |_| project_normalization_invalid(input),
        |_| {
            mux::mux2_lazy(
                cmp::eq(
                    kind,
                    ExecHandoffNormalizationProjectorKind::RejectHandoffExists,
                ),
                (),
                |_| project_normalization_handoff_exists(input),
                |_| {
                    mux::mux2_lazy(
                        cmp::eq(
                            kind,
                            ExecHandoffNormalizationProjectorKind::RejectFrontIdentity,
                        ),
                        (),
                        |_| project_normalization_front_identity(input),
                        |_| {
                            mux::mux2_lazy(
                                cmp::eq(
                                    kind,
                                    ExecHandoffNormalizationProjectorKind::RejectPidCache,
                                ),
                                (),
                                |_| project_normalization_pid_cache(input),
                                |_| project_normalization_commit(input),
                            )
                        },
                    )
                },
            )
        },
    )
}

fn flag_pattern_matches(pattern: &[Option<bool>], facts: &[bool]) -> bool {
    cmp::eq(pattern.len(), facts.len())
        && pattern
            .iter()
            .zip(facts.iter())
            .all(|(cell, fact)| lut::cell_eq(*cell, *fact))
}

fn chip_exec_handoff_verify_envelope(
    policy: &V3ExecHandoffColdPolicy,
    state: V3ExecHandoffChainState,
) -> HandoffStepResult {
    let V3ExecHandoffChainState::EnvelopeCheck {
        transfer_schema,
        previous_schema,
        pid_schema,
        target_matches,
        distinct_valid_id,
        pid_identity_valid,
        listeners_exact_match,
        process_facts,
    } = &state
    else {
        return Ok(ControlFlow::Continue(state));
    };
    let schema_ok = logic::and3(
        cmp::eq(*transfer_schema, policy.expected_schema_version),
        cmp::eq(*previous_schema, policy.expected_schema_version),
        cmp::eq(*pid_schema, policy.expected_schema_version),
    );
    let identity_ok = logic::and4(
        *target_matches,
        *distinct_valid_id,
        *pid_identity_valid,
        *listeners_exact_match,
    );
    let facts = [true, schema_ok, identity_ok, process_facts.is_some()];
    let outcome = decide_one(
        policy.envelope_rows,
        |(is_envelope, schema, identity, has_process, _)| {
            flag_pattern_matches(&[*is_envelope, *schema, *identity, *has_process], &facts)
        },
        |(_, _, _, _, outcome)| *outcome,
    )
    .map_err(|_| "exec handoff envelope table ambiguous or incomplete".to_string())?;
    let projector = decide_one(
        ENVELOPE_PROJECTORS,
        |(decision, _)| cmp::eq(*decision, outcome),
        |(_, kind)| *kind,
    )
    .map_err(|_| "exec handoff envelope projector table ambiguous or incomplete".to_string())?;
    project_exec_handoff_envelope(projector, state)
}

fn chip_exec_handoff_verify_process_ownership(
    policy: &V3ExecHandoffColdPolicy,
    state: V3ExecHandoffChainState,
) -> HandoffStepResult {
    let V3ExecHandoffChainState::ProcessOwnershipCheck(facts) = &state else {
        return Ok(ControlFlow::Continue(state));
    };
    let ownership_ok = logic::all(&[
        facts.right_process,
        facts.previous_records_match,
        facts.status_is_starting,
        facts.stale_control_absent,
        facts.target_records_consistent,
    ]);
    let flags = [true, ownership_ok, facts.placement.is_some()];
    let outcome = decide_one(
        policy.ownership_rows,
        |(is_ownership, facts_ok, has_placement, _)| {
            flag_pattern_matches(&[*is_ownership, *facts_ok, *has_placement], &flags)
        },
        |(_, _, _, outcome)| *outcome,
    )
    .map_err(|_| "exec handoff ownership table ambiguous or incomplete".to_string())?;
    let projector = decide_one(
        OWNERSHIP_PROJECTORS,
        |(decision, _)| cmp::eq(*decision, outcome),
        |(_, kind)| *kind,
    )
    .map_err(|_| "exec handoff ownership projector table ambiguous or incomplete".to_string())?;
    project_exec_handoff_ownership(projector, state)
}

impl
    V3L0FlagPlaPolicy<
        V3ExecHandoffChainState,
        ControlFlow<V3ExecHandoffDecision, V3ExecHandoffChainState>,
    > for V3ExecHandoffColdPolicy
{
    type Decision = V3ExecHandoffNormalizationPla;
    type Flags = [bool; 4];

    fn pla_rows(&self) -> &'static [V3L0FlagPlaRow<Self::Decision>] {
        self.normalization_pla_rows
    }

    fn extract_flags(&self, input: &V3ExecHandoffChainState) -> Self::Flags {
        let V3ExecHandoffChainState::CheckpointPlacementCheck(placement) = input else {
            return [false, false, false, false];
        };
        let handoff_conflict = logic::or(
            logic::and(
                self.live_exec,
                logic::not(logic::and(
                    placement.front_in_previous,
                    placement.provider_in_previous,
                )),
            ),
            logic::and(
                placement.front_in_previous,
                logic::not(placement.provider_in_previous),
            ),
        );
        let front_invalid = logic::not(placement.existing_front_valid);
        let pid_conflict = logic::and(
            placement.pid_cache_exists,
            logic::or(self.live_exec, logic::not(placement.pid_cache_authorized)),
        );
        [true, handoff_conflict, front_invalid, pid_conflict]
    }

    fn project_pla_output(
        &self,
        input: V3ExecHandoffChainState,
        decision: Self::Decision,
    ) -> HandoffStepResult {
        let projector = decide_one(
            NORMALIZATION_PROJECTORS,
            |(tag, _)| cmp::eq(*tag, decision),
            |(_, kind)| *kind,
        )
        .map_err(|_| "exec handoff normalization projector table ambiguous".to_string())?;
        project_exec_handoff_normalization(projector, (input, self.live_exec))
    }

    fn pla_error(&self) -> &'static str {
        "exec handoff normalization PLA table incomplete or ambiguous"
    }
}

#[compile_chips]
#[rustfmt::skip]
pub(crate) fn v3_lifecycle_exec_handoff_chain() -> StaticChain<V3ExecHandoffColdPolicy, V3ExecHandoffChainState, V3ExecHandoffDecision, 3> {
    StaticChain::bind_chips(
        "routecodex.v3.lifecycle.exec_handoff",
        "exec-handoff-facts",
        "exec-handoff-decision",
        [
            Chip::new(
                "verify_transfer_envelope",
                "exec-handoff-facts",
                "verified-transfer-envelope",
                Effect::Pure,
                chip_exec_handoff_verify_envelope,
            ),
            Chip::new(
                "verify_process_ownership",
                "verified-transfer-envelope",
                "verified-process-ownership",
                Effect::Pure,
                chip_exec_handoff_verify_process_ownership,
            ),
            Chip::new(
                "routecodex.v3.l0.decide_flag_pla",
                "verified-process-ownership",
                "exec-handoff-decision",
                Effect::Pure,
                l0_decide_flag_pla,
            ),
        ],
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCHEMA: u16 = 7;

    fn envelope_state(process_facts: Option<V3ExecHandoffProcessFacts>) -> V3ExecHandoffChainState {
        V3ExecHandoffChainState::EnvelopeCheck {
            transfer_schema: SCHEMA,
            previous_schema: SCHEMA,
            pid_schema: SCHEMA,
            target_matches: true,
            distinct_valid_id: true,
            pid_identity_valid: true,
            listeners_exact_match: true,
            process_facts,
        }
    }

    fn placement_state() -> V3ExecHandoffChainState {
        V3ExecHandoffChainState::CheckpointPlacementCheck(V3ExecHandoffPlacementFacts {
            front_in_previous: true,
            provider_in_previous: true,
            front_already_at_target: false,
            existing_front_valid: true,
            pid_cache_exists: false,
            pid_cache_authorized: false,
        })
    }

    fn run(
        policy: &V3ExecHandoffColdPolicy,
        state: V3ExecHandoffChainState,
    ) -> V3ExecHandoffDecision {
        v3_lifecycle_exec_handoff_chain()
            .run(policy, state)
            .unwrap()
    }

    #[test]
    fn envelope_accepts_or_rejects_from_table() {
        let policy = V3ExecHandoffColdPolicy::new(SCHEMA, false);
        assert_eq!(
            run(&policy, envelope_state(None)),
            V3ExecHandoffDecision::EnvelopeAccepted
        );
        let bad = V3ExecHandoffChainState::EnvelopeCheck {
            transfer_schema: SCHEMA - 1,
            previous_schema: SCHEMA,
            pid_schema: SCHEMA,
            target_matches: true,
            distinct_valid_id: true,
            pid_identity_valid: true,
            listeners_exact_match: true,
            process_facts: None,
        };
        assert_eq!(
            run(&policy, bad),
            V3ExecHandoffDecision::RejectIdentity("invalid previous-release transfer")
        );
        let ownership = V3ExecHandoffProcessFacts {
            right_process: true,
            previous_records_match: true,
            status_is_starting: true,
            stale_control_absent: true,
            target_records_consistent: true,
            placement: None,
        };
        assert_eq!(
            run(&policy, envelope_state(Some(ownership))),
            V3ExecHandoffDecision::ProcessOwnershipAccepted
        );
    }

    #[test]
    fn normalization_commits_or_rejects_by_live_exec() {
        let live = V3ExecHandoffColdPolicy::new(SCHEMA, false);
        assert_eq!(
            run(&live, placement_state()),
            V3ExecHandoffDecision::CommitNormalization {
                rename_front_to_target: true,
                write_target_instance: true,
                write_successor_pid_cache: true,
            }
        );
        let exec = V3ExecHandoffChainState::CheckpointPlacementCheck(V3ExecHandoffPlacementFacts {
            front_in_previous: true,
            provider_in_previous: false,
            existing_front_valid: true,
            ..V3ExecHandoffPlacementFacts::default()
        });
        assert_eq!(
            run(&live, exec),
            V3ExecHandoffDecision::RejectIdentity("previous-release target handoff already exists")
        );
        let exec_policy = V3ExecHandoffColdPolicy::new(SCHEMA, true);
        assert_eq!(
            run(&exec_policy, placement_state()),
            V3ExecHandoffDecision::CommitNormalization {
                rename_front_to_target: true,
                write_target_instance: false,
                write_successor_pid_cache: false,
            }
        );
    }
}
