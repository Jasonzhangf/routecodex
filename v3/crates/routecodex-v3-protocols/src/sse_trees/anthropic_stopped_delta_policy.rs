// @chip:circuit-pure
//! Pure zero-branch decision circuit for Anthropic stopped-block deltas.
//!
//! The original imperative match decided how a delta arriving after a block
//! was stopped should be applied in place, ignored, re-emitted as a synthetic
//! block, or rejected. That discrete policy is frozen here as an ordered
//! `@table:decisions` PLA row table; the circuit only evaluates the table and
//! projects the action.

use appsdk_chip_compiler::compile_chips;
use pipeline_runtime::ontology::{Chip, CompositeChip, Effect, StaticChain};
use pipeline_runtime::operators::{cmp, logic};
use routecodex_v3_config::table_fsm;

use super::anthropic_sse_tree::V3AnthropicSseBlockKind;

/// Action for a delta received after its block was stopped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StoppedBlockDeltaAction {
    ApplyInPlace,
    Ignore,
    AppendSyntheticStoppedBlock(V3AnthropicSseBlockKind),
    Reject,
}

/// Hot facts extracted from one stopped-block delta by the reducer shell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StoppedDeltaFacts<'a> {
    pub delta_type: &'a str,
    pub block_kind: Option<&'a V3AnthropicSseBlockKind>,
    pub is_empty_payload: bool,
}

/// Row of the stopped-delta decision table. `None` cells are don't-care.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoppedDeltaRule {
    delta_type: Option<&'static str>,
    block_kind: Option<&'static V3AnthropicSseBlockKind>,
    is_empty_payload: Option<bool>,
    action: StoppedBlockDeltaAction,
}

// @table:decisions object=AnthropicStoppedBlockDelta module=anthropic-sse
#[rustfmt::skip]
const STOPPED_DELTA_RULES: &[StoppedDeltaRule] = &[
    StoppedDeltaRule { delta_type: Some("signature_delta"),  block_kind: Some(&V3AnthropicSseBlockKind::Thinking),  is_empty_payload: None,             action: StoppedBlockDeltaAction::ApplyInPlace },
    StoppedDeltaRule { delta_type: Some("signature_delta"),  block_kind: None,                                          is_empty_payload: None,             action: StoppedBlockDeltaAction::Ignore },
    StoppedDeltaRule { delta_type: Some("text_delta"),       block_kind: None,                                          is_empty_payload: Some(true),       action: StoppedBlockDeltaAction::Ignore },
    StoppedDeltaRule { delta_type: Some("thinking_delta"),  block_kind: None,                                          is_empty_payload: Some(true),       action: StoppedBlockDeltaAction::Ignore },
    StoppedDeltaRule { delta_type: Some("input_json_delta"), block_kind: None,                                          is_empty_payload: Some(true),       action: StoppedBlockDeltaAction::Ignore },
    StoppedDeltaRule { delta_type: Some("text_delta"),       block_kind: Some(&V3AnthropicSseBlockKind::Text),     is_empty_payload: Some(false),      action: StoppedBlockDeltaAction::ApplyInPlace },
    StoppedDeltaRule { delta_type: Some("thinking_delta"),  block_kind: Some(&V3AnthropicSseBlockKind::Thinking),  is_empty_payload: Some(false),      action: StoppedBlockDeltaAction::ApplyInPlace },
    StoppedDeltaRule { delta_type: Some("text_delta"),       block_kind: None,                                          is_empty_payload: Some(false),      action: StoppedBlockDeltaAction::AppendSyntheticStoppedBlock(V3AnthropicSseBlockKind::Text) },
    StoppedDeltaRule { delta_type: Some("thinking_delta"),  block_kind: None,                                          is_empty_payload: Some(false),      action: StoppedBlockDeltaAction::AppendSyntheticStoppedBlock(V3AnthropicSseBlockKind::Thinking) },
    StoppedDeltaRule { delta_type: Some("input_json_delta"), block_kind: None,                                          is_empty_payload: Some(false),      action: StoppedBlockDeltaAction::Reject },
];

/// Typed cold policy holding the stopped-delta decision table.
#[derive(Debug, Clone, Copy)]
pub struct AnthropicStoppedDeltaPolicyTable {
    rules: &'static [StoppedDeltaRule],
}

impl AnthropicStoppedDeltaPolicyTable {
    pub const DEFAULT: Self = Self {
        rules: STOPPED_DELTA_RULES,
    };
}

fn rule_matches(rule: &StoppedDeltaRule, facts: &StoppedDeltaFacts) -> bool {
    let type_ok = rule
        .delta_type
        .is_none_or(|expected| cmp::eq(expected, facts.delta_type));
    let kind_ok = rule.block_kind.is_none_or(|expected| {
        facts
            .block_kind
            .is_none_or(|actual| cmp::eq(expected, actual))
    });
    let empty_ok = rule
        .is_empty_payload
        .is_none_or(|value| cmp::eq(value, facts.is_empty_payload));
    logic::and(type_ok, logic::and(kind_ok, empty_ok))
}

fn chip_classify_stopped_delta(
    cold: &AnthropicStoppedDeltaPolicyTable,
    facts: StoppedDeltaFacts<'_>,
) -> Result<StoppedBlockDeltaAction, String> {
    table_fsm::decide_one(
        cold.rules,
        |rule| rule_matches(rule, &facts),
        |rule| rule.action.clone(),
    )
    .map_err(|_| "anthropic stopped-delta table incomplete or ambiguous".to_string())
}

fn chip_project_stopped_delta(
    _cold: &AnthropicStoppedDeltaPolicyTable,
    decision: StoppedBlockDeltaAction,
) -> Result<StoppedBlockDeltaAction, String> {
    Ok(decision)
}

#[compile_chips(typed)]
#[rustfmt::skip]
pub fn anthropic_stopped_delta_circuit<'a>(
) -> impl CompositeChip<AnthropicStoppedDeltaPolicyTable, StoppedDeltaFacts<'a>, StoppedBlockDeltaAction> {
    StaticChain::bind_chips(
        "routecodex.v3.sse.anthropic_stopped_delta",
        "stopped-delta-facts",
        "stopped-delta-action-decision",
        [
            Chip::new(
                "classify_stopped_delta",
                "stopped-delta-facts",
                "stopped-delta-action",
                Effect::Pure,
                chip_classify_stopped_delta,
            ),
            Chip::new(
                "project_stopped_delta",
                "stopped-delta-action",
                "stopped-delta-action-decision",
                Effect::Pure,
                chip_project_stopped_delta,
            ),
        ],
    )
}

/// Evaluate the stopped-delta decision table for the supplied facts.
///
/// A table failure defaults to applying the delta in place, matching the
/// original fallback branch.
pub fn classify_stopped_block_delta(
    block_kind: &V3AnthropicSseBlockKind,
    delta_type: &str,
    is_empty_payload: bool,
) -> StoppedBlockDeltaAction {
    let facts = StoppedDeltaFacts {
        delta_type,
        block_kind: Some(block_kind),
        is_empty_payload,
    };
    anthropic_stopped_delta_circuit()
        .run(&AnthropicStoppedDeltaPolicyTable::DEFAULT, facts)
        .unwrap_or(StoppedBlockDeltaAction::ApplyInPlace)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signature_delta_is_accepted_only_on_thinking() {
        assert_eq!(
            classify_stopped_block_delta(
                &V3AnthropicSseBlockKind::Thinking,
                "signature_delta",
                false
            ),
            StoppedBlockDeltaAction::ApplyInPlace
        );
        assert_eq!(
            classify_stopped_block_delta(&V3AnthropicSseBlockKind::Text, "signature_delta", false),
            StoppedBlockDeltaAction::Ignore
        );
    }

    #[test]
    fn empty_payload_deltas_are_ignored() {
        for delta_type in ["text_delta", "thinking_delta", "input_json_delta"] {
            assert_eq!(
                classify_stopped_block_delta(&V3AnthropicSseBlockKind::Text, delta_type, true),
                StoppedBlockDeltaAction::Ignore
            );
        }
    }

    #[test]
    fn non_empty_deltas_are_appended_synthetic_or_rejected() {
        assert_eq!(
            classify_stopped_block_delta(&V3AnthropicSseBlockKind::Text, "text_delta", false),
            StoppedBlockDeltaAction::ApplyInPlace
        );
        assert_eq!(
            classify_stopped_block_delta(
                &V3AnthropicSseBlockKind::Thinking,
                "thinking_delta",
                false
            ),
            StoppedBlockDeltaAction::ApplyInPlace
        );
        assert_eq!(
            classify_stopped_block_delta(&V3AnthropicSseBlockKind::ToolUse, "text_delta", false),
            StoppedBlockDeltaAction::AppendSyntheticStoppedBlock(V3AnthropicSseBlockKind::Text)
        );
        assert_eq!(
            classify_stopped_block_delta(&V3AnthropicSseBlockKind::Text, "thinking_delta", false),
            StoppedBlockDeltaAction::AppendSyntheticStoppedBlock(V3AnthropicSseBlockKind::Thinking)
        );
        assert_eq!(
            classify_stopped_block_delta(
                &V3AnthropicSseBlockKind::ToolUse,
                "input_json_delta",
                false
            ),
            StoppedBlockDeltaAction::Reject
        );
        assert_eq!(
            classify_stopped_block_delta(&V3AnthropicSseBlockKind::Text, "other_delta", false),
            StoppedBlockDeltaAction::ApplyInPlace
        );
    }
}
