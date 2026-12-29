// @chip:circuit-pure
//! Pure outbound-format selection and classification policy circuit.
//!
//! The tables below are the single owner for provider-wire names, Chat role
//! families, Responses text-format classes and tool-declaration projection
//! classifications. The `StaticChain` circuit resolves the standard
//! transport intent (`stream` emission) from entry/target/intent facts; all
//! discrete classification is table-driven, the shell keeps no second policy.

use super::request_outbound_format::V3OutboundTargetProtocol;
use appsdk_chip_compiler::compile_chips;
use pipeline_runtime::ontology::{Chip, CompositeChip, Effect, StaticChain};
use pipeline_runtime::operators::{cmp, logic};
use routecodex_v3_config::table_fsm::{enabled_key, select};

use crate::hub_v1::{V3HubEntryProtocol, V3HubProviderWireProtocol, V3HubTransportIntent};

// @table:decisions object=OutboundTargetName module=outbound-format
const OUTBOUND_TARGET_NAMES: &[(V3OutboundTargetProtocol, &str)] = &[
    (V3OutboundTargetProtocol::OpenAiResponses, "responses"),
    (V3OutboundTargetProtocol::OpenAiChat, "openai_chat"),
    (V3OutboundTargetProtocol::Anthropic, "anthropic"),
    (V3OutboundTargetProtocol::Gemini, "gemini"),
];

// @table:protocols id=outbound.system_instruction_roles direction=wire
const SYSTEM_INSTRUCTION_ROLES: &[(&str, bool)] = &[("system", true), ("developer", true)];
const TOOL_RESULT_ROLES: &[(&str, bool)] = &[("tool", true)];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ResponsesTextFormatClass {
    Text,
    JsonObject,
    JsonSchema,
    Unsupported,
}

// @table:decisions object=ResponsesTextFormatClasses module=runtime-outbound
const RESPONSES_TEXT_FORMAT_CLASSES: &[(&str, ResponsesTextFormatClass)] = &[
    ("text", ResponsesTextFormatClass::Text),
    ("json_object", ResponsesTextFormatClass::JsonObject),
    ("json_schema", ResponsesTextFormatClass::JsonSchema),
];

// @table:decisions object=ChatRoleWireAlias module=outbound-format
const ROLE_WIRE_ALIASES: &[(&str, &str)] = &[("developer", "system")];

const RETAINED_TOOL_RESULT_PART_TYPES: &[(&str, bool)] = &[("image_url", true), ("file", true)];

/// Cold policy carrying every outbound-format decision table. The circuit and
/// the pure lookup helpers read through this typed cold slot; no `()` policy.
pub(crate) struct V3OutboundFormatPolicyColdTable {
    outbound_names: &'static [(V3OutboundTargetProtocol, &'static str)],
    system_roles: &'static [(&'static str, bool)],
    tool_result_roles: &'static [(&'static str, bool)],
    format_classes: &'static [(&'static str, ResponsesTextFormatClass)],
    role_aliases: &'static [(&'static str, &'static str)],
    retained_part_types: &'static [(&'static str, bool)],
}

const DEFAULT_COLD: V3OutboundFormatPolicyColdTable = V3OutboundFormatPolicyColdTable {
    outbound_names: OUTBOUND_TARGET_NAMES,
    system_roles: SYSTEM_INSTRUCTION_ROLES,
    tool_result_roles: TOOL_RESULT_ROLES,
    format_classes: RESPONSES_TEXT_FORMAT_CLASSES,
    role_aliases: ROLE_WIRE_ALIASES,
    retained_part_types: RETAINED_TOOL_RESULT_PART_TYPES,
};

/// Hot transport-intent facts sampled at the outbound request boundary.
pub(crate) struct OutboundTransportFacts {
    pub(crate) entry: V3HubEntryProtocol,
    pub(crate) target: V3HubProviderWireProtocol,
    pub(crate) intent: V3HubTransportIntent,
}

struct TransportFactBits {
    entry_is_gemini: bool,
    target_is_gemini: bool,
    intent_is_sse: bool,
}

/// Resolved standard transport intent for the outbound request.
pub(crate) struct OutboundTransportDecision {
    pub(crate) emit_stream: bool,
}

fn chip_classify_transport_facts(
    cold: &V3OutboundFormatPolicyColdTable,
    facts: OutboundTransportFacts,
) -> Result<TransportFactBits, String> {
    let _ = cold;
    let entry_is_gemini = cmp::eq(facts.entry, V3HubEntryProtocol::Gemini);
    let target_is_gemini = cmp::eq(facts.target, V3HubProviderWireProtocol::Gemini);
    let intent_is_sse = cmp::eq(facts.intent, V3HubTransportIntent::Sse);
    Ok(TransportFactBits {
        entry_is_gemini,
        target_is_gemini,
        intent_is_sse,
    })
}

fn chip_decide_transport_stream(
    _cold: &V3OutboundFormatPolicyColdTable,
    bits: TransportFactBits,
) -> Result<OutboundTransportDecision, String> {
    let emit_stream = logic::and3(
        bits.entry_is_gemini,
        logic::not(bits.target_is_gemini),
        bits.intent_is_sse,
    );
    Ok(OutboundTransportDecision { emit_stream })
}

#[compile_chips(typed)]
#[rustfmt::skip]
fn outbound_format_transport_circuit() -> impl CompositeChip<V3OutboundFormatPolicyColdTable, OutboundTransportFacts, OutboundTransportDecision> {
    StaticChain::bind_chips(
        "v3.hub_v1.outbound_format.transport_intent",
        "transport-facts",
        "transport-decision",
        [
            Chip::new(
                "classify_transport_facts",
                "transport-facts",
                "transport-fact-bits",
                Effect::Pure,
                chip_classify_transport_facts,
            ),
            Chip::new(
                "decide_transport_stream",
                "transport-fact-bits",
                "transport-decision",
                Effect::Pure,
                chip_decide_transport_stream,
            ),
        ],
    )
}

/// Resolve whether the standard outbound request must carry a `stream` flag.
///
/// Behavior-identical to the original guarded condition: a Gemini entry
/// targeting a non-Gemini wire over SSE emits `stream=true`; every other
/// combination leaves the payload untouched.
pub(crate) fn emit_standard_stream(
    entry: V3HubEntryProtocol,
    target: V3HubProviderWireProtocol,
    intent: V3HubTransportIntent,
) -> bool {
    outbound_format_transport_circuit()
        .run(
            &DEFAULT_COLD,
            OutboundTransportFacts {
                entry,
                target,
                intent,
            },
        )
        .map(|decision| decision.emit_stream)
        .expect("transport intent circuit resolves every entry/target/intent combination")
}

/// Outbound target selector -> registered outbound wire name.
pub(crate) fn outbound_target_name(target: V3OutboundTargetProtocol) -> &'static str {
    select(DEFAULT_COLD.outbound_names, |row| cmp::eq(row.0, target))
        .map(|row| row.1)
        .expect("outbound target name table covers every target protocol")
}

/// Roles that carry an instruction block in the system/system-instruction slot.
pub(crate) fn is_system_instruction_role(role: &str) -> bool {
    enabled_key(DEFAULT_COLD.system_roles, role)
}

/// Roles that deliver a tool result turn.
pub(crate) fn is_tool_result_role(role: &str) -> bool {
    enabled_key(DEFAULT_COLD.tool_result_roles, role)
}

/// Classify a Responses `text.format` type into its outbound projection class.
pub(crate) fn classify_responses_text_format(format_type: &str) -> ResponsesTextFormatClass {
    select(DEFAULT_COLD.format_classes, |(candidate, _)| {
        cmp::eq(*candidate, format_type)
    })
    .map(|(_, class)| *class)
    .unwrap_or(ResponsesTextFormatClass::Unsupported)
}

/// Registered outbound wire alias for a canonical Chat role, if any.
pub(crate) fn role_wire_alias(role: &str) -> Option<&'static str> {
    select(DEFAULT_COLD.role_aliases, |(candidate, _)| {
        cmp::eq(*candidate, role)
    })
    .map(|(_, alias)| *alias)
}

/// Part type retained alongside a tool-result turn instead of being harvested.
pub(crate) fn is_retained_tool_result_part_type(part_type: &str) -> bool {
    enabled_key(DEFAULT_COLD.retained_part_types, part_type)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outbound_target_names_cover_every_target() {
        for target in [
            V3OutboundTargetProtocol::OpenAiResponses,
            V3OutboundTargetProtocol::OpenAiChat,
            V3OutboundTargetProtocol::Anthropic,
            V3OutboundTargetProtocol::Gemini,
        ] {
            assert!(!outbound_target_name(target).is_empty());
        }
    }

    #[test]
    fn role_families_match_the_closed_role_sets() {
        assert!(is_system_instruction_role("system"));
        assert!(is_system_instruction_role("developer"));
        assert!(!is_system_instruction_role("user"));
        assert!(is_tool_result_role("tool"));
        assert!(!is_tool_result_role("assistant"));
    }

    #[test]
    fn responses_text_format_classification_is_closed() {
        assert_eq!(
            classify_responses_text_format("text"),
            ResponsesTextFormatClass::Text
        );
        assert_eq!(
            classify_responses_text_format("json_object"),
            ResponsesTextFormatClass::JsonObject
        );
        assert_eq!(
            classify_responses_text_format("json_schema"),
            ResponsesTextFormatClass::JsonSchema
        );
        assert_eq!(
            classify_responses_text_format("xml"),
            ResponsesTextFormatClass::Unsupported
        );
    }

    #[test]
    fn transport_stream_matches_the_original_guarded_condition() {
        let entries = [
            V3HubEntryProtocol::Responses,
            V3HubEntryProtocol::Anthropic,
            V3HubEntryProtocol::Gemini,
            V3HubEntryProtocol::OpenAiChat,
        ];
        let targets = [
            V3HubProviderWireProtocol::Responses,
            V3HubProviderWireProtocol::OpenAiChat,
            V3HubProviderWireProtocol::Anthropic,
            V3HubProviderWireProtocol::Gemini,
        ];
        let intents = [V3HubTransportIntent::Json, V3HubTransportIntent::Sse];
        for entry in entries {
            for target in targets {
                for intent in intents {
                    let expected = entry == V3HubEntryProtocol::Gemini
                        && target != V3HubProviderWireProtocol::Gemini
                        && intent == V3HubTransportIntent::Sse;
                    assert_eq!(emit_standard_stream(entry, target, intent), expected);
                }
            }
        }
    }
}
