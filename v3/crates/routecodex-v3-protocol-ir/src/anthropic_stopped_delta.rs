// @chip:circuit-pure
//! Pure zero-branch decision circuit for Anthropic stopped-block deltas.
//!
//! The discrete stopped-delta policy lives in one ordered `@table:decisions`
//! PLA row table; the circuit only evaluates the table and projects the action.

use pipeline_runtime::operators::{cmp, logic};
use routecodex_v3_config::table_fsm;

use crate::anthropic_stream::V3AnthropicSseBlockKind;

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

fn classify_stopped_delta_row(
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
    classify_stopped_delta_row(&AnthropicStoppedDeltaPolicyTable::DEFAULT, facts)
        .unwrap_or(StoppedBlockDeltaAction::ApplyInPlace)
}
