// @chip:circuit-pure
//! Pure zero-branch decision circuit for OpenAI Chat SSE choice deltas.
//!
//! The original imperative priority chain classified a choice delta into one
//! semantic field and listed that field's consumed wire names. That discrete
//! policy is frozen here as an ordered `@table:decisions` PLA row table plus a
//! consumed-field lookup table; the circuit only evaluates the tables and
//! projects the decision.

use appsdk_chip_compiler::compile_chips;
use pipeline_runtime::ontology::{Chip, CompositeChip, Effect, StaticChain};
use pipeline_runtime::operators::{cmp, lut};
use routecodex_v3_config::table_fsm;

/// Semantic classification of one OpenAI Chat choice delta.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenAiChatDeltaKind {
    ToolCalls,
    Text,
    Reasoning,
    Refusal,
    Role,
    Empty,
}

/// Hot facts extracted from one choice delta by the reducer shell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OpenAiChatDeltaFacts {
    pub has_tool_calls: bool,
    pub has_content: bool,
    pub has_reasoning: bool,
    pub has_refusal: bool,
    pub has_role: bool,
}

/// PLA row: `[tool_calls, content, reasoning, refusal, role]`; `None` cells
/// are don't-care.
type DeltaKindRow = ([Option<bool>; 5], OpenAiChatDeltaKind);

// @table:decisions object=OpenAiChatDeltaKind module=sse
#[rustfmt::skip]
const OPENAI_CHAT_DELTA_KIND_RULES: &[DeltaKindRow] = &[
    ([Some(true),  None,         None,         None,         None],        OpenAiChatDeltaKind::ToolCalls),
    ([Some(false), Some(true),  None,         None,         None],        OpenAiChatDeltaKind::Text),
    ([Some(false), Some(false), Some(true),  None,         None],        OpenAiChatDeltaKind::Reasoning),
    ([Some(false), Some(false), Some(false), Some(true),  None],        OpenAiChatDeltaKind::Refusal),
    ([Some(false), Some(false), Some(false), Some(false), Some(true)], OpenAiChatDeltaKind::Role),
];

// @table:decisions object=OpenAiChatDeltaConsumedField module=sse
const OPENAI_CHAT_DELTA_CONSUMED_FIELDS: &[(OpenAiChatDeltaKind, &[&str])] = &[
    (OpenAiChatDeltaKind::ToolCalls, &["tool_calls"]),
    (OpenAiChatDeltaKind::Text, &["content"]),
    (
        OpenAiChatDeltaKind::Reasoning,
        &["reasoning_content", "reasoning"],
    ),
    (OpenAiChatDeltaKind::Refusal, &["refusal"]),
    (OpenAiChatDeltaKind::Role, &["role"]),
    (OpenAiChatDeltaKind::Empty, &[]),
];

/// Typed cold policy holding the delta kind and consumed-field tables.
#[derive(Debug, Clone, Copy)]
pub struct OpenAiChatDeltaPolicyTable {
    kind_rules: &'static [DeltaKindRow],
    consumed_fields: &'static [(OpenAiChatDeltaKind, &'static [&'static str])],
}

impl OpenAiChatDeltaPolicyTable {
    pub const DEFAULT: Self = Self {
        kind_rules: OPENAI_CHAT_DELTA_KIND_RULES,
        consumed_fields: OPENAI_CHAT_DELTA_CONSUMED_FIELDS,
    };
}

/// Decision projected by the circuit: classification plus consumed wire fields.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OpenAiChatDeltaDecision {
    pub kind: OpenAiChatDeltaKind,
    pub consumed: &'static [&'static str],
}

fn pattern_matches(pattern: &[Option<bool>], facts: &[bool]) -> bool {
    cmp::eq(pattern.len(), facts.len())
        && pattern
            .iter()
            .zip(facts.iter())
            .all(|(cell, fact)| lut::cell_eq(*cell, *fact))
}

fn chip_classify_delta(
    cold: &OpenAiChatDeltaPolicyTable,
    facts: OpenAiChatDeltaFacts,
) -> Result<OpenAiChatDeltaKind, String> {
    let flags = [
        facts.has_tool_calls,
        facts.has_content,
        facts.has_reasoning,
        facts.has_refusal,
        facts.has_role,
    ];
    table_fsm::decide_one(
        cold.kind_rules,
        |(pattern, _)| pattern_matches(pattern, &flags),
        |(_, kind)| *kind,
    )
    .map_err(|_| "openai chat delta kind table incomplete or ambiguous".to_string())
}

fn chip_project_consumed(
    cold: &OpenAiChatDeltaPolicyTable,
    kind: OpenAiChatDeltaKind,
) -> Result<OpenAiChatDeltaDecision, String> {
    let consumed = table_fsm::select(cold.consumed_fields, |(row_kind, _)| {
        cmp::eq(*row_kind, kind)
    })
    .map(|(_, fields)| *fields)
    .unwrap_or(&[]);
    Ok(OpenAiChatDeltaDecision { kind, consumed })
}

#[compile_chips(typed)]
#[rustfmt::skip]
pub fn openai_chat_delta_circuit(
) -> impl CompositeChip<OpenAiChatDeltaPolicyTable, OpenAiChatDeltaFacts, OpenAiChatDeltaDecision> {
    StaticChain::bind_chips(
        "routecodex.v3.sse.openai_chat_delta",
        "openai-chat-delta-facts",
        "openai-chat-delta-decision",
        [
            Chip::new(
                "classify_delta",
                "openai-chat-delta-facts",
                "openai-chat-delta-kind",
                Effect::Pure,
                chip_classify_delta,
            ),
            Chip::new(
                "project_consumed",
                "openai-chat-delta-kind",
                "openai-chat-delta-decision",
                Effect::Pure,
                chip_project_consumed,
            ),
        ],
    )
}

/// Evaluate the delta kind and consumed-field tables for the supplied facts.
///
/// A table failure defaults to an empty delta with no consumed field.
pub fn classify_openai_chat_delta(facts: OpenAiChatDeltaFacts) -> OpenAiChatDeltaDecision {
    openai_chat_delta_circuit()
        .run(&OpenAiChatDeltaPolicyTable::DEFAULT, facts)
        .unwrap_or(OpenAiChatDeltaDecision {
            kind: OpenAiChatDeltaKind::Empty,
            consumed: &[],
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_priority_order_into_kind_and_consumed_fields() {
        let tool_calls = classify_openai_chat_delta(OpenAiChatDeltaFacts {
            has_tool_calls: true,
            has_content: true,
            has_reasoning: false,
            has_refusal: false,
            has_role: false,
        });
        assert_eq!(tool_calls.kind, OpenAiChatDeltaKind::ToolCalls);
        assert_eq!(tool_calls.consumed, &["tool_calls"]);

        let text = classify_openai_chat_delta(OpenAiChatDeltaFacts {
            has_tool_calls: false,
            has_content: true,
            has_reasoning: true,
            has_refusal: false,
            has_role: false,
        });
        assert_eq!(text.kind, OpenAiChatDeltaKind::Text);
        assert_eq!(text.consumed, &["content"]);

        let reasoning = classify_openai_chat_delta(OpenAiChatDeltaFacts {
            has_tool_calls: false,
            has_content: false,
            has_reasoning: true,
            has_refusal: true,
            has_role: false,
        });
        assert_eq!(reasoning.kind, OpenAiChatDeltaKind::Reasoning);
        assert_eq!(reasoning.consumed, &["reasoning_content", "reasoning"]);

        let refusal = classify_openai_chat_delta(OpenAiChatDeltaFacts {
            has_tool_calls: false,
            has_content: false,
            has_reasoning: false,
            has_refusal: true,
            has_role: true,
        });
        assert_eq!(refusal.kind, OpenAiChatDeltaKind::Refusal);
        assert_eq!(refusal.consumed, &["refusal"]);

        let role = classify_openai_chat_delta(OpenAiChatDeltaFacts {
            has_tool_calls: false,
            has_content: false,
            has_reasoning: false,
            has_refusal: false,
            has_role: true,
        });
        assert_eq!(role.kind, OpenAiChatDeltaKind::Role);
        assert_eq!(role.consumed, &["role"]);

        let empty = classify_openai_chat_delta(OpenAiChatDeltaFacts {
            has_tool_calls: false,
            has_content: false,
            has_reasoning: false,
            has_refusal: false,
            has_role: false,
        });
        assert_eq!(empty.kind, OpenAiChatDeltaKind::Empty);
        assert_eq!(empty.consumed, &[] as &[&str]);
    }
}
