// @chip:circuit-pure
//! Pure outbound-format selection and classification policy circuit.
//!
//! The tables below are the single owner for provider-wire names, Chat role
//! families, Responses text-format classes, Gemini reasoning effort levels and
//! reasoning capability tags. The `StaticChain` circuit resolves the standard
//! transport intent (`stream` emission) from entry/target/intent facts; all
//! discrete classification is table-driven, the shell keeps no second policy.

use super::request_outbound_format::V3OutboundTargetProtocol;
use appsdk_chip_compiler::compile_chips;
use pipeline_runtime::ontology::{Chip, CompositeChip, Effect, StaticChain};
use pipeline_runtime::operators::{cmp, logic};
use routecodex_v3_config::table_fsm::select;

use crate::hub_v1::{V3HubEntryProtocol, V3HubProviderWireProtocol, V3HubTransportIntent};

// @table:decisions object=OutboundTargetName module=outbound-format
const OUTBOUND_TARGET_NAMES: &[(V3OutboundTargetProtocol, &str)] = &[
    (V3OutboundTargetProtocol::OpenAiResponses, "responses"),
    (V3OutboundTargetProtocol::OpenAiChat, "openai_chat"),
    (V3OutboundTargetProtocol::Anthropic, "anthropic"),
    (V3OutboundTargetProtocol::Gemini, "gemini"),
];

// @table:decisions object=ChatRoleFamily module=outbound-format
const SYSTEM_INSTRUCTION_ROLES: &[(&str, bool)] = &[("system", true), ("developer", true)];
const NON_ASSISTANT_ROLES: &[(&str, bool)] =
    &[("user", true), ("system", true), ("developer", true)];
// @table:decisions object=ToolResultRoles module=runtime-outbound
const TOOL_RESULT_ROLES: &[(&str, bool)] = &[("tool", true)];

// @table:decisions object=ResponsesTextFormatClass module=outbound-format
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

// @table:decisions object=ChatRoleFamily module=outbound-format
const ASSISTANT_ROLES: &[(&str, bool)] = &[("assistant", true)];

// @table:decisions object=GeminiNativeRoleAlias module=outbound-format
const GEMINI_NATIVE_ROLE_ALIASES: &[(&str, &str)] = &[("assistant", "model")];

// @table:decisions object=ToolResultPartType module=outbound-format
const RETAINED_TOOL_RESULT_PART_TYPES: &[(&str, bool)] = &[("image_url", true), ("file", true)];

// @table:decisions object=OpenAiSearchToolKind module=outbound-format
const UNMAPPED_OPENAI_SEARCH_KINDS: &[(&str, bool)] = &[
    ("web_search", true),
    ("web_search_preview", true),
    ("web_search_preview_2025_03_11", true),
];

// @table:decisions object=ToolChoiceKind module=outbound-format
const REQUIRED_TOOL_CHOICE_KINDS: &[(&str, bool)] = &[("required", true)];
const HOSTED_TOOL_SEARCH_KINDS: &[(&str, bool)] = &[("tool_search", true)];

// @table:decisions object=ChatProviderToolKind module=outbound-format
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ChatProviderToolKindClass {
    Function,
    ToolSearch,
    Custom,
    Unmapped,
}

// @table:decisions object=ChatProviderToolKindClasses module=runtime-outbound
const CHAT_PROVIDER_TOOL_KIND_CLASSES: &[(&str, ChatProviderToolKindClass)] = &[
    ("function", ChatProviderToolKindClass::Function),
    ("tool_search", ChatProviderToolKindClass::ToolSearch),
    ("custom", ChatProviderToolKindClass::Custom),
];

// @table:decisions object=ToolFieldFamily module=outbound-format
const CUSTOM_TOOL_RETAINED_FIELDS: &[(&str, bool)] = &[
    ("type", true),
    ("name", true),
    ("description", true),
    ("format", true),
];
// @table:decisions object=ToolSearchRetainedFields module=runtime-outbound
const TOOL_SEARCH_RETAINED_FIELDS: &[(&str, bool)] = &[
    ("type", true),
    ("execution", true),
    ("description", true),
    ("parameters", true),
];
// @table:decisions object=FunctionToolRetainedFields module=runtime-outbound
const FUNCTION_TOOL_RETAINED_FIELDS: &[(&str, bool)] = &[
    ("name", true),
    ("description", true),
    ("parameters", true),
    ("strict", true),
];

// @table:decisions object=GeminiToolChoiceField module=outbound-format
const GEMINI_TOOL_CHOICE_FIELDS: &[(&str, bool)] = &[
    ("type", true),
    ("mode", true),
    ("allowed_function_names", true),
    ("allowedFunctionNames", true),
    ("name", true),
    ("function", true),
];

// @table:decisions object=GeminiNativeRequestField module=outbound-format
const GEMINI_NATIVE_RESTORED_EXCLUDED_FIELDS: &[(&str, bool)] = &[
    ("tools", true),
    ("toolConfig", true),
    ("generationConfig", true),
];

// @table:decisions object=GeminiToolDeclarationType module=outbound-format
const GEMINI_EXCLUDED_TOOL_DECLARATION_TYPES: &[(&str, bool)] =
    &[("namespace", true), ("function", true), ("custom", true)];

// @table:decisions object=GeminiReasoningLevel module=outbound-format
const GEMINI_REASONING_EFFORT_LEVELS: &[(&str, bool)] = &[
    ("minimal", true),
    ("low", true),
    ("medium", true),
    ("high", true),
];

// @table:decisions object=GeminiReasoningCapability module=outbound-format
const GEMINI_REASONING_CAPABILITIES: &[(&str, bool)] = &[("reasoning", true), ("thinking", true)];

/// Cold policy carrying every outbound-format decision table. The circuit and
/// the pure lookup helpers read through this typed cold slot; no `()` policy.
pub(crate) struct V3OutboundFormatPolicyColdTable {
    outbound_names: &'static [(V3OutboundTargetProtocol, &'static str)],
    system_roles: &'static [(&'static str, bool)],
    non_assistant_roles: &'static [(&'static str, bool)],
    tool_result_roles: &'static [(&'static str, bool)],
    format_classes: &'static [(&'static str, ResponsesTextFormatClass)],
    role_aliases: &'static [(&'static str, &'static str)],
    assistant_roles: &'static [(&'static str, bool)],
    gemini_role_aliases: &'static [(&'static str, &'static str)],
    retained_part_types: &'static [(&'static str, bool)],
    unmapped_search_kinds: &'static [(&'static str, bool)],
    required_choice_kinds: &'static [(&'static str, bool)],
    hosted_search_kinds: &'static [(&'static str, bool)],
    tool_kind_classes: &'static [(&'static str, ChatProviderToolKindClass)],
    custom_tool_fields: &'static [(&'static str, bool)],
    tool_search_fields: &'static [(&'static str, bool)],
    function_tool_fields: &'static [(&'static str, bool)],
    gemini_tool_choice_fields: &'static [(&'static str, bool)],
    gemini_native_excluded_fields: &'static [(&'static str, bool)],
    gemini_excluded_tool_decl_types: &'static [(&'static str, bool)],
    effort_levels: &'static [(&'static str, bool)],
    reasoning_capabilities: &'static [(&'static str, bool)],
}

const DEFAULT_COLD: V3OutboundFormatPolicyColdTable = V3OutboundFormatPolicyColdTable {
    outbound_names: OUTBOUND_TARGET_NAMES,
    system_roles: SYSTEM_INSTRUCTION_ROLES,
    non_assistant_roles: NON_ASSISTANT_ROLES,
    tool_result_roles: TOOL_RESULT_ROLES,
    format_classes: RESPONSES_TEXT_FORMAT_CLASSES,
    role_aliases: ROLE_WIRE_ALIASES,
    assistant_roles: ASSISTANT_ROLES,
    gemini_role_aliases: GEMINI_NATIVE_ROLE_ALIASES,
    retained_part_types: RETAINED_TOOL_RESULT_PART_TYPES,
    unmapped_search_kinds: UNMAPPED_OPENAI_SEARCH_KINDS,
    required_choice_kinds: REQUIRED_TOOL_CHOICE_KINDS,
    hosted_search_kinds: HOSTED_TOOL_SEARCH_KINDS,
    tool_kind_classes: CHAT_PROVIDER_TOOL_KIND_CLASSES,
    custom_tool_fields: CUSTOM_TOOL_RETAINED_FIELDS,
    tool_search_fields: TOOL_SEARCH_RETAINED_FIELDS,
    function_tool_fields: FUNCTION_TOOL_RETAINED_FIELDS,
    gemini_tool_choice_fields: GEMINI_TOOL_CHOICE_FIELDS,
    gemini_native_excluded_fields: GEMINI_NATIVE_RESTORED_EXCLUDED_FIELDS,
    gemini_excluded_tool_decl_types: GEMINI_EXCLUDED_TOOL_DECLARATION_TYPES,
    effort_levels: GEMINI_REASONING_EFFORT_LEVELS,
    reasoning_capabilities: GEMINI_REASONING_CAPABILITIES,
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

fn member_in_table(rows: &[(&str, bool)], key: &str) -> bool {
    select(rows, |(candidate, _)| cmp::eq(*candidate, key))
        .map(|(_, keep)| *keep)
        .unwrap_or(false)
}

/// Roles that carry an instruction block in the system/system-instruction slot.
pub(crate) fn is_system_instruction_role(role: &str) -> bool {
    member_in_table(DEFAULT_COLD.system_roles, role)
}

/// Roles that are not the assistant turn in the canonical Chat history.
pub(crate) fn is_non_assistant_role(role: &str) -> bool {
    member_in_table(DEFAULT_COLD.non_assistant_roles, role)
}

/// Roles that deliver a tool result turn.
pub(crate) fn is_tool_result_role(role: &str) -> bool {
    member_in_table(DEFAULT_COLD.tool_result_roles, role)
}

/// The assistant turn role in the canonical Chat history.
pub(crate) fn is_assistant_role(role: &str) -> bool {
    member_in_table(DEFAULT_COLD.assistant_roles, role)
}

/// Gemini native wire role for a canonical Chat role; unknown roles map to `user`.
pub(crate) fn gemini_native_role(role: &str) -> &'static str {
    select(DEFAULT_COLD.gemini_role_aliases, |(candidate, _)| {
        cmp::eq(*candidate, role)
    })
    .map(|(_, alias)| *alias)
    .unwrap_or("user")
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
    member_in_table(DEFAULT_COLD.retained_part_types, part_type)
}

/// Unmapped hosted OpenAI search tool kind that cannot reach a Chat wire.
pub(crate) fn is_unmapped_openai_search_kind(kind: Option<&str>) -> bool {
    kind.is_some_and(|kind| member_in_table(DEFAULT_COLD.unmapped_search_kinds, kind))
}

/// `tool_choice` kind that forces a required tool selection.
pub(crate) fn is_required_tool_choice_kind(kind: Option<&str>) -> bool {
    kind.is_some_and(|kind| member_in_table(DEFAULT_COLD.required_choice_kinds, kind))
}

/// `tool_choice` kind naming a hosted tool-search selection.
pub(crate) fn is_hosted_tool_search_kind(kind: Option<&str>) -> bool {
    kind.is_some_and(|kind| member_in_table(DEFAULT_COLD.hosted_search_kinds, kind))
}

/// Classify a provider tool declaration kind into its projection family.
pub(crate) fn classify_chat_provider_tool_kind(kind: Option<&str>) -> ChatProviderToolKindClass {
    let Some(kind) = kind else {
        return ChatProviderToolKindClass::Unmapped;
    };
    select(DEFAULT_COLD.tool_kind_classes, |(candidate, _)| {
        cmp::eq(*candidate, kind)
    })
    .map(|(_, class)| *class)
    .unwrap_or(ChatProviderToolKindClass::Unmapped)
}

/// Field retained by the custom tool projection family.
pub(crate) fn is_retained_custom_tool_field(field: &str) -> bool {
    member_in_table(DEFAULT_COLD.custom_tool_fields, field)
}

/// Field retained by the tool-search projection family.
pub(crate) fn is_retained_tool_search_field(field: &str) -> bool {
    member_in_table(DEFAULT_COLD.tool_search_fields, field)
}

/// Field list retained by the function tool projection family.
pub(crate) fn function_tool_retained_fields() -> &'static [(&'static str, bool)] {
    DEFAULT_COLD.function_tool_fields
}

/// Field accepted on a Gemini `tool_choice` object.
pub(crate) fn is_gemini_tool_choice_field(field: &str) -> bool {
    member_in_table(DEFAULT_COLD.gemini_tool_choice_fields, field)
}

/// Native Gemini request field excluded from the restored native record.
pub(crate) fn is_gemini_native_excluded_field(field: &str) -> bool {
    member_in_table(DEFAULT_COLD.gemini_native_excluded_fields, field)
}

/// Tool declaration type excluded from the Gemini native tools array.
pub(crate) fn is_gemini_excluded_tool_declaration_type(kind: &str) -> bool {
    member_in_table(DEFAULT_COLD.gemini_excluded_tool_decl_types, kind)
}

/// Recognized Gemini reasoning effort level (`minimal`/`low`/`medium`/`high`).
pub(crate) fn is_gemini_reasoning_effort_level(level: &str) -> bool {
    member_in_table(DEFAULT_COLD.effort_levels, level)
}

/// Recognized model capability tag that enables Gemini reasoning projection.
pub(crate) fn supports_gemini_reasoning(capability: &str) -> bool {
    member_in_table(DEFAULT_COLD.reasoning_capabilities, capability)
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
        assert!(is_non_assistant_role("user"));
        assert!(is_non_assistant_role("system"));
        assert!(!is_non_assistant_role("assistant"));
        assert!(is_tool_result_role("tool"));
        assert!(!is_tool_result_role("assistant"));
    }

    #[test]
    fn gemini_native_role_maps_assistant_to_model_and_others_to_user() {
        assert!(is_assistant_role("assistant"));
        assert!(!is_assistant_role("user"));
        assert_eq!(gemini_native_role("assistant"), "model");
        assert_eq!(gemini_native_role("user"), "user");
        assert_eq!(gemini_native_role("system"), "user");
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

    #[test]
    fn gemini_reasoning_levels_and_capabilities_are_recognized() {
        for level in ["minimal", "low", "medium", "high"] {
            assert!(is_gemini_reasoning_effort_level(level));
        }
        assert!(!is_gemini_reasoning_effort_level("ultra"));
        for capability in ["reasoning", "thinking"] {
            assert!(supports_gemini_reasoning(capability));
        }
        assert!(!supports_gemini_reasoning("vision"));
    }
}
