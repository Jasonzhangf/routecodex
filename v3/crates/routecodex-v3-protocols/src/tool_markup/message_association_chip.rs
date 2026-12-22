// @chip:circuit-pure
//! Pure zero-branch decision circuit for Responses tool-markup message
//! association.
//!
//! The original imperative chain associated an event with its message in a
//! priority order: explicit `item` first, then `part`, then the declared event
//! rule. That priority policy is frozen here as an ordered `@table:decisions`
//! PLA row table; the circuit only evaluates the table and projects the flag.

use appsdk_chip_compiler::compile_chips;
use pipeline_runtime::ontology::{Chip, CompositeChip, Effect, StaticChain};
use pipeline_runtime::operators::{cmp, lut};
use routecodex_v3_config::table_fsm;

/// Hot facts extracted from one Responses event by the rewrite shell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MessageAssociationFacts {
    pub has_item: bool,
    pub item_is_message: bool,
    pub has_part: bool,
    pub part_is_output_text: bool,
    pub rule_association: bool,
}

/// PLA row: `[has_item, item_is_message, has_part, part_is_output_text,
/// rule_association]`; `None` cells are don't-care.
type AssociationRow = ([Option<bool>; 5], bool);

// @table:decisions object=ResponsesMessageAssociation module=tool-markup
#[rustfmt::skip]
const MESSAGE_ASSOCIATION_RULES: &[AssociationRow] = &[
    ([Some(true),  Some(true),  None,         None,         None],        true),
    ([Some(true),  Some(false), None,         None,         None],        false),
    ([Some(false), None,        Some(true),  Some(true),   None],        true),
    ([Some(false), None,        Some(true),  Some(false),  None],        false),
    ([Some(false), None,        Some(false), None,        Some(true)],  true),
    ([Some(false), None,        Some(false), None,        Some(false)], false),
];

/// Typed cold policy holding the association decision table.
#[derive(Debug, Clone, Copy)]
pub struct MessageAssociationPolicyTable {
    rules: &'static [AssociationRow],
}

impl MessageAssociationPolicyTable {
    pub const DEFAULT: Self = Self {
        rules: MESSAGE_ASSOCIATION_RULES,
    };
}

fn pattern_matches(pattern: &[Option<bool>], facts: &[bool]) -> bool {
    cmp::eq(pattern.len(), facts.len())
        && pattern
            .iter()
            .zip(facts.iter())
            .all(|(cell, fact)| lut::cell_eq(*cell, *fact))
}

fn chip_decide_association(
    cold: &MessageAssociationPolicyTable,
    facts: MessageAssociationFacts,
) -> Result<bool, String> {
    let flags = [
        facts.has_item,
        facts.item_is_message,
        facts.has_part,
        facts.part_is_output_text,
        facts.rule_association,
    ];
    table_fsm::decide_one(
        cold.rules,
        |(pattern, _)| pattern_matches(pattern, &flags),
        |(_, association)| *association,
    )
    .map_err(|_| "responses message association table incomplete or ambiguous".to_string())
}

fn chip_project_association(
    _cold: &MessageAssociationPolicyTable,
    decision: bool,
) -> Result<bool, String> {
    Ok(decision)
}

#[compile_chips(typed)]
#[rustfmt::skip]
pub fn message_association_circuit(
) -> impl CompositeChip<MessageAssociationPolicyTable, MessageAssociationFacts, bool> {
    StaticChain::bind_chips(
        "routecodex.v3.tool_markup.message_association",
        "association-facts",
        "association-result",
        [
            Chip::new(
                "decide_association",
                "association-facts",
                "association-decision",
                Effect::Pure,
                chip_decide_association,
            ),
            Chip::new(
                "project_association",
                "association-decision",
                "association-result",
                Effect::Pure,
                chip_project_association,
            ),
        ],
    )
}

/// Evaluate the association decision table for the supplied facts.
///
/// A table failure defaults to no association, matching the original rule.
pub fn requires_message_association(facts: MessageAssociationFacts) -> bool {
    message_association_circuit()
        .run(&MessageAssociationPolicyTable::DEFAULT, facts)
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_item_takes_priority_over_part_and_rule() {
        let message_item = MessageAssociationFacts {
            has_item: true,
            item_is_message: true,
            has_part: true,
            part_is_output_text: false,
            rule_association: true,
        };
        assert!(requires_message_association(message_item));

        let non_message_item = MessageAssociationFacts {
            has_item: true,
            item_is_message: false,
            has_part: true,
            part_is_output_text: true,
            rule_association: true,
        };
        assert!(!requires_message_association(non_message_item));
    }

    #[test]
    fn part_and_rule_fallback_order_are_preserved() {
        let text_part = MessageAssociationFacts {
            has_item: false,
            item_is_message: false,
            has_part: true,
            part_is_output_text: true,
            rule_association: false,
        };
        assert!(requires_message_association(text_part));

        let other_part = MessageAssociationFacts {
            has_item: false,
            item_is_message: false,
            has_part: true,
            part_is_output_text: false,
            rule_association: false,
        };
        assert!(!requires_message_association(other_part));

        let rule_only = MessageAssociationFacts {
            has_item: false,
            item_is_message: false,
            has_part: false,
            part_is_output_text: false,
            rule_association: true,
        };
        assert!(requires_message_association(rule_only));

        let neither = MessageAssociationFacts {
            has_item: false,
            item_is_message: false,
            has_part: false,
            part_is_output_text: false,
            rule_association: false,
        };
        assert!(!requires_message_association(neither));
    }
}
