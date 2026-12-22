// @chip:circuit-pure
//! Pure zero-branch decision circuit for tool-markup alternate-value rendering.
//!
//! The original imperative match classified a parameter value into either a
//! quoted JSON string or a pass-through raw JSON fragment. That discrete policy
//! is frozen here as an ordered `@table:decisions` row table; the circuit only
//! evaluates the table and projects the render decision.

use appsdk_chip_compiler::compile_chips;
use pipeline_runtime::ontology::{Chip, CompositeChip, Effect, StaticChain};
use pipeline_runtime::operators::{cmp, logic};
use routecodex_v3_config::table_fsm;

use super::parser::ToolMarkupParamKind;

/// Render decision for an alternate-value argument fragment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AlternateValueRender {
    /// Quote the fragment as a JSON string.
    Quote,
    /// Pass the fragment through as already-valid JSON text.
    Raw,
}

/// Row of the alternate-value decision table. `None` cells are don't-care.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AlternateValueRule {
    kind: Option<Option<ToolMarkupParamKind>>,
    number: Option<bool>,
    boolean: Option<bool>,
    starts_array: Option<bool>,
    starts_object: Option<bool>,
    valid_json: Option<bool>,
    starts_quote: Option<bool>,
    render: AlternateValueRender,
}

// @table:decisions object=ToolMarkupAlternateValueRender module=tool-markup
#[rustfmt::skip]
const ALTERNATE_VALUE_RULES: &[AlternateValueRule] = &[
    AlternateValueRule { kind: Some(Some(ToolMarkupParamKind::String)), number: None,    boolean: None,    starts_array: None,    starts_object: None,    valid_json: None,    starts_quote: None,    render: AlternateValueRender::Quote },
    AlternateValueRule { kind: Some(Some(ToolMarkupParamKind::Number)), number: Some(true),  boolean: None,    starts_array: None,    starts_object: None,    valid_json: None,    starts_quote: None,    render: AlternateValueRender::Raw },
    AlternateValueRule { kind: Some(Some(ToolMarkupParamKind::Boolean)), number: None,    boolean: Some(true), starts_array: None,    starts_object: None,    valid_json: None,    starts_quote: None,    render: AlternateValueRender::Raw },
    AlternateValueRule { kind: Some(Some(ToolMarkupParamKind::Array)), number: None,    boolean: None,    starts_array: Some(true),  starts_object: None,    valid_json: Some(true), starts_quote: None,    render: AlternateValueRender::Raw },
    AlternateValueRule { kind: Some(Some(ToolMarkupParamKind::Object)), number: None,    boolean: None,    starts_array: None,    starts_object: Some(true),  valid_json: Some(true), starts_quote: None,    render: AlternateValueRender::Raw },
    AlternateValueRule { kind: Some(Some(ToolMarkupParamKind::Other)), number: None,    boolean: None,    starts_array: None,    starts_object: None,    valid_json: Some(true), starts_quote: Some(false), render: AlternateValueRender::Raw },
    AlternateValueRule { kind: Some(None), number: None,    boolean: None,    starts_array: None,    starts_object: None,    valid_json: Some(true), starts_quote: Some(false), render: AlternateValueRender::Raw },
];

/// Hot facts extracted from one alternate-value fragment by the lexical shell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AlternateValueFacts {
    pub kind: Option<ToolMarkupParamKind>,
    pub valid_json: bool,
    pub number: bool,
    pub boolean: bool,
    pub starts_array: bool,
    pub starts_object: bool,
    pub starts_quote: bool,
}

/// Typed cold policy holding the alternate-value decision table.
#[derive(Debug, Clone, Copy)]
pub struct ToolMarkupAlternateValuePolicyTable {
    rules: &'static [AlternateValueRule],
}

impl ToolMarkupAlternateValuePolicyTable {
    pub const DEFAULT: Self = Self {
        rules: ALTERNATE_VALUE_RULES,
    };
}

fn rule_matches(rule: &AlternateValueRule, facts: &AlternateValueFacts) -> bool {
    let kind_ok = rule
        .kind
        .is_none_or(|expected| cmp::eq(expected, facts.kind));
    let number_ok = rule.number.is_none_or(|value| cmp::eq(value, facts.number));
    let boolean_ok = rule
        .boolean
        .is_none_or(|value| cmp::eq(value, facts.boolean));
    let array_ok = rule
        .starts_array
        .is_none_or(|value| cmp::eq(value, facts.starts_array));
    let object_ok = rule
        .starts_object
        .is_none_or(|value| cmp::eq(value, facts.starts_object));
    let json_ok = rule
        .valid_json
        .is_none_or(|value| cmp::eq(value, facts.valid_json));
    let quote_ok = rule
        .starts_quote
        .is_none_or(|value| cmp::eq(value, facts.starts_quote));
    logic::and(
        kind_ok,
        logic::and(
            number_ok,
            logic::and(
                boolean_ok,
                logic::and(
                    array_ok,
                    logic::and(object_ok, logic::and(json_ok, quote_ok)),
                ),
            ),
        ),
    )
}

fn chip_decide_render(
    cold: &ToolMarkupAlternateValuePolicyTable,
    facts: AlternateValueFacts,
) -> Result<AlternateValueRender, String> {
    table_fsm::decide_one(
        cold.rules,
        |rule| rule_matches(rule, &facts),
        |rule| rule.render,
    )
    .map_err(|_| "tool-markup alternate-value table incomplete or ambiguous".to_string())
}

fn chip_project_render(
    _cold: &ToolMarkupAlternateValuePolicyTable,
    decision: AlternateValueRender,
) -> Result<AlternateValueRender, String> {
    Ok(decision)
}

#[compile_chips(typed)]
#[rustfmt::skip]
pub fn tool_markup_alternate_value_circuit() -> impl CompositeChip<ToolMarkupAlternateValuePolicyTable, AlternateValueFacts, AlternateValueRender> {
    StaticChain::bind_chips(
        "routecodex.v3.tool_markup.alternate_value",
        "alternate-value-facts",
        "alternate-value-render",
        [
            Chip::new(
                "decide_render",
                "alternate-value-facts",
                "alternate-value-decision",
                Effect::Pure,
                chip_decide_render,
            ),
            Chip::new(
                "project_render",
                "alternate-value-decision",
                "alternate-value-render",
                Effect::Pure,
                chip_project_render,
            ),
        ],
    )
}

/// Evaluate the alternate-value decision table for the supplied facts.
///
/// A table failure defaults to quoting the fragment, matching the original
/// fallback behavior exactly.
pub fn render_alternate_value(facts: AlternateValueFacts) -> AlternateValueRender {
    tool_markup_alternate_value_circuit()
        .run(&ToolMarkupAlternateValuePolicyTable::DEFAULT, facts)
        .unwrap_or(AlternateValueRender::Quote)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts(kind: Option<ToolMarkupParamKind>, text: &str) -> AlternateValueFacts {
        let valid_json = serde_json::from_str::<serde::de::IgnoredAny>(text).is_ok();
        let number =
            matches!(text.as_bytes().first().copied(), Some(b'-' | b'0'..=b'9')) && valid_json;
        let boolean = matches!(text, "true" | "false");
        AlternateValueFacts {
            kind,
            valid_json,
            number,
            boolean,
            starts_array: text.starts_with('['),
            starts_object: text.starts_with('{'),
            starts_quote: text.starts_with('"'),
        }
    }

    #[test]
    fn quoted_string_fragments_are_quoted() {
        assert_eq!(
            render_alternate_value(facts(Some(ToolMarkupParamKind::String), "hello")),
            AlternateValueRender::Quote
        );
        assert_eq!(
            render_alternate_value(facts(None, "plain text")),
            AlternateValueRender::Quote
        );
    }

    #[test]
    fn valid_numeric_boolean_array_object_fragments_pass_through() {
        assert_eq!(
            render_alternate_value(facts(Some(ToolMarkupParamKind::Number), "42")),
            AlternateValueRender::Raw
        );
        assert_eq!(
            render_alternate_value(facts(Some(ToolMarkupParamKind::Boolean), "true")),
            AlternateValueRender::Raw
        );
        assert_eq!(
            render_alternate_value(facts(Some(ToolMarkupParamKind::Array), "[1, 2]")),
            AlternateValueRender::Raw
        );
        assert_eq!(
            render_alternate_value(facts(Some(ToolMarkupParamKind::Object), "{\"a\": 1}")),
            AlternateValueRender::Raw
        );
        assert_eq!(
            render_alternate_value(facts(Some(ToolMarkupParamKind::Other), "123")),
            AlternateValueRender::Raw
        );
        assert_eq!(
            render_alternate_value(facts(None, "{\"a\": 1}")),
            AlternateValueRender::Raw
        );
    }

    #[test]
    fn non_json_or_quoted_fragments_are_quoted() {
        assert_eq!(
            render_alternate_value(facts(Some(ToolMarkupParamKind::Array), "[1, 2")),
            AlternateValueRender::Quote
        );
        assert_eq!(
            render_alternate_value(facts(Some(ToolMarkupParamKind::Object), "{\"a\"")),
            AlternateValueRender::Quote
        );
        assert_eq!(
            render_alternate_value(facts(None, "\"already quoted\"")),
            AlternateValueRender::Quote
        );
    }
}
