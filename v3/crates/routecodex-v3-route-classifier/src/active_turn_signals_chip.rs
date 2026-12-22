// @chip:circuit-pure
//! Pure zero-branch classification/derivation circuit for the route classifier
//! active-turn facts.
//!
//! The thin shell in `active_turn.rs` projects raw request payload into typed
//! entries; this circuit owns the discrete turn-entry kind, part kind, role and
//! tool-category decisions, driven by `@table:decisions` rows and AppSDK
//! combinational operators (`cmp`, `logic`, `lut`, `mux`). No handwritten
//! `if` / `match` policy branch lives outside `#[cfg(test)]`.

use appsdk_chip_compiler::compile_chips;
use pipeline_runtime::ontology::{Chip, CompositeChip, Effect, StaticChain};
use pipeline_runtime::operators::{cmp, logic, mux};
use routecodex_v3_fsm::select;

use crate::{ResponsesTurnKind, ResponsesTurnRole, RouteToolCallClassification, TurnPartKind};

// @table:decisions object=ActiveTurnPartKindName module=route-classifier
const ACTIVE_TURN_PART_KIND_NAME_ROWS: &[(&str, TurnPartKind)] = &[
    ("tool_call", TurnPartKind::ToolCall),
    ("tool_use", TurnPartKind::ToolCall),
    ("function_call", TurnPartKind::ToolCall),
    ("functioncall", TurnPartKind::ToolCall),
    ("tool_result", TurnPartKind::ToolOutput),
    ("tool_output", TurnPartKind::ToolOutput),
    ("function_call_output", TurnPartKind::ToolOutput),
    ("function_response", TurnPartKind::ToolOutput),
    ("functionresponse", TurnPartKind::ToolOutput),
];

// @table:decisions object=ActiveTurnResponsesKindName module=route-classifier
const ACTIVE_TURN_RESPONSES_KIND_NAME_ROWS: &[(&str, ResponsesTurnKind)] = &[
    ("input_text", ResponsesTurnKind::Text),
    ("output_text", ResponsesTurnKind::Text),
    ("text", ResponsesTurnKind::Text),
    ("function_call", ResponsesTurnKind::ToolCall),
    ("tool_call", ResponsesTurnKind::ToolCall),
    ("custom_tool_call", ResponsesTurnKind::ToolCall),
    ("function_call_output", ResponsesTurnKind::ToolOutput),
    ("tool_call_output", ResponsesTurnKind::ToolOutput),
    ("custom_tool_call_output", ResponsesTurnKind::ToolOutput),
    ("compaction", ResponsesTurnKind::Compaction),
    ("reasoning", ResponsesTurnKind::Reasoning),
];

// @table:decisions object=ActiveTurnResponsesKindRole module=route-classifier
const ACTIVE_TURN_RESPONSES_KIND_ROLE_ROWS: &[(ResponsesTurnKind, ResponsesTurnRole)] = &[
    (ResponsesTurnKind::ToolCall, ResponsesTurnRole::Assistant),
    (ResponsesTurnKind::Reasoning, ResponsesTurnRole::Assistant),
    (ResponsesTurnKind::ToolOutput, ResponsesTurnRole::Tool),
    (ResponsesTurnKind::Text, ResponsesTurnRole::Other),
    (ResponsesTurnKind::Image, ResponsesTurnRole::Other),
    (ResponsesTurnKind::Compaction, ResponsesTurnRole::Other),
    (ResponsesTurnKind::Other, ResponsesTurnRole::Other),
];

// @table:decisions object=ActiveTurnResponsesRoleName module=route-classifier
const ACTIVE_TURN_RESPONSES_ROLE_NAME_ROWS: &[(&str, ResponsesTurnRole)] = &[
    ("user", ResponsesTurnRole::User),
    ("assistant", ResponsesTurnRole::Assistant),
    ("tool", ResponsesTurnRole::Tool),
    ("system", ResponsesTurnRole::System),
];

// @table:decisions object=ActiveTurnToolCategory module=route-classifier
const ACTIVE_TURN_TOOL_CATEGORY_ROWS: &[(&str, &str)] = &[
    ("thinking", "accepted"),
    ("coding", "accepted"),
    ("search", "accepted"),
    ("websearch", "accepted"),
    ("other", "accepted"),
];

// @table:decisions object=ActiveTurnImageObjectKey module=route-classifier
const ACTIVE_TURN_IMAGE_OBJECT_KEY_ROWS: &[(&str, &str)] = &[
    ("image_url", "key"),
    ("inline_data", "key"),
    ("file_data", "key"),
    ("inlineData", "key"),
    ("fileData", "key"),
];

// @table:decisions object=ActiveTurnImageCarrierType module=route-classifier
const ACTIVE_TURN_IMAGE_CARRIER_TYPE_ROWS: &[(&str, &str)] = &[
    ("function_call_output", "carrier"),
    ("tool_call_output", "carrier"),
    ("custom_tool_call_output", "carrier"),
    ("tool_result", "carrier"),
    ("tool_output", "carrier"),
];

// @table:decisions object=ActiveTurnTextLikeType module=route-classifier
const ACTIVE_TURN_TEXT_LIKE_TYPE_ROWS: &[(&str, &str)] = &[
    ("text", "text"),
    ("input_text", "text"),
    ("output_text", "text"),
];

// @table:decisions object=ActiveTurnUserEntryType module=route-classifier
const ACTIVE_TURN_USER_ENTRY_TYPE_ROWS: &[(&str, &str)] = &[
    ("input_text", "user"),
    ("output_text", "user"),
    ("text", "user"),
    ("image", "user"),
];

// @table:decisions object=ActiveTurnNonUserOutputType module=route-classifier
const ACTIVE_TURN_NON_USER_OUTPUT_TYPE_ROWS: &[(&str, &str)] = &[
    ("function_call_output", "non_user"),
    ("tool_call_output", "non_user"),
    ("custom_tool_call_output", "non_user"),
];

// @table:decisions object=ActiveTurnToolCallTypeName module=route-classifier
const ACTIVE_TURN_TOOL_CALL_TYPE_NAME_ROWS: &[(&str, &str)] = &[("web_search_call", "web_search")];

/// Cold policy carrying every active-turn decision table. The pure circuit
/// never reads a discrete rule from `()`.
#[derive(Debug, Clone, Copy)]
pub struct V3ActiveTurnColdPolicy {
    pub part_kind_name_rows: &'static [(&'static str, TurnPartKind)],
    pub responses_kind_name_rows: &'static [(&'static str, ResponsesTurnKind)],
    pub responses_kind_role_rows: &'static [(ResponsesTurnKind, ResponsesTurnRole)],
    pub responses_role_name_rows: &'static [(&'static str, ResponsesTurnRole)],
    pub tool_category_rows: &'static [(&'static str, &'static str)],
    pub image_object_key_rows: &'static [(&'static str, &'static str)],
    pub image_carrier_type_rows: &'static [(&'static str, &'static str)],
    pub text_like_type_rows: &'static [(&'static str, &'static str)],
    pub user_entry_type_rows: &'static [(&'static str, &'static str)],
    pub non_user_output_type_rows: &'static [(&'static str, &'static str)],
    pub tool_call_type_name_rows: &'static [(&'static str, &'static str)],
}

pub const DEFAULT_ACTIVE_TURN_COLD_POLICY: V3ActiveTurnColdPolicy = V3ActiveTurnColdPolicy {
    part_kind_name_rows: ACTIVE_TURN_PART_KIND_NAME_ROWS,
    responses_kind_name_rows: ACTIVE_TURN_RESPONSES_KIND_NAME_ROWS,
    responses_kind_role_rows: ACTIVE_TURN_RESPONSES_KIND_ROLE_ROWS,
    responses_role_name_rows: ACTIVE_TURN_RESPONSES_ROLE_NAME_ROWS,
    tool_category_rows: ACTIVE_TURN_TOOL_CATEGORY_ROWS,
    image_object_key_rows: ACTIVE_TURN_IMAGE_OBJECT_KEY_ROWS,
    image_carrier_type_rows: ACTIVE_TURN_IMAGE_CARRIER_TYPE_ROWS,
    text_like_type_rows: ACTIVE_TURN_TEXT_LIKE_TYPE_ROWS,
    user_entry_type_rows: ACTIVE_TURN_USER_ENTRY_TYPE_ROWS,
    non_user_output_type_rows: ACTIVE_TURN_NON_USER_OUTPUT_TYPE_ROWS,
    tool_call_type_name_rows: ACTIVE_TURN_TOOL_CALL_TYPE_NAME_ROWS,
};

/// Compact per-entry facts supplied by the projection shell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActiveTurnFacts {
    pub role_str: Option<String>,
    pub type_value: String,
    pub has_function_call: bool,
    pub has_function_response: bool,
    pub is_user_entry: bool,
    pub is_output_text: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ActiveTurnVerdict {
    pub kind: ResponsesTurnKind,
    pub role: ResponsesTurnRole,
    pub part_kind: TurnPartKind,
    pub is_tool_call: bool,
    pub is_tool_output: bool,
    pub is_image: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ActiveTurnSignalFlags {
    pub latest_is_user: bool,
    pub has_tool_output: bool,
    pub has_tool_call: bool,
    pub has_image: bool,
}

const _: () = assert!(std::mem::size_of::<ActiveTurnFacts>() <= 128);
const _: () = assert!(std::mem::size_of::<ActiveTurnVerdict>() <= 128);
const _: () = assert!(std::mem::size_of::<ActiveTurnSignalFlags>() <= 128);

/// Classify a Responses entry type into its typed kind.
pub fn classify_responses_kind(
    cold: &V3ActiveTurnColdPolicy,
    type_value: &str,
) -> ResponsesTurnKind {
    let image_flag = logic::or3(
        cmp::eq(type_value, "image"),
        type_value.contains("input_image"),
        type_value.contains("output_image"),
    );
    let explicit = select(cold.responses_kind_name_rows, |row| {
        cmp::eq(row.0, type_value)
    })
    .map(|row| row.1);
    mux::mux_opt(
        explicit,
        mux::mux2(
            image_flag,
            ResponsesTurnKind::Image,
            ResponsesTurnKind::Other,
        ),
    )
}

/// Classify a Chat/Gemini part object type into its typed part kind.
pub fn classify_part_kind(
    cold: &V3ActiveTurnColdPolicy,
    type_value: &str,
    has_function_call: bool,
    has_function_response: bool,
) -> TurnPartKind {
    let explicit =
        select(cold.part_kind_name_rows, |row| cmp::eq(row.0, type_value)).map(|row| row.1);
    let image_flag = type_value.contains("image");
    let derived_kind = mux::mux2(
        has_function_call,
        TurnPartKind::ToolCall,
        mux::mux2(image_flag, TurnPartKind::Image, TurnPartKind::Text),
    );
    mux::mux2(
        has_function_response,
        TurnPartKind::ToolOutput,
        mux::mux_opt(explicit, derived_kind),
    )
}

/// Resolve the typed role for a Responses entry from its kind, role string and
/// user-entry fact.
pub fn classify_responses_role(
    cold: &V3ActiveTurnColdPolicy,
    kind: ResponsesTurnKind,
    role_str: Option<&str>,
    is_user_entry: bool,
    is_output_text: bool,
) -> ResponsesTurnRole {
    let role_lookup =
        select(cold.responses_role_name_rows, |row| Some(row.0) == role_str).map(|row| row.1);
    let kind_role = select(cold.responses_kind_role_rows, |row| cmp::eq(row.0, kind))
        .map(|row| row.1)
        .unwrap_or(ResponsesTurnRole::Other);
    let kind_fallback = mux::mux_opt(
        role_lookup,
        mux::mux2(is_output_text, ResponsesTurnRole::Assistant, kind_role),
    );
    let user_route = mux::mux2(is_user_entry, ResponsesTurnRole::User, kind_fallback);
    mux::mux2(
        cmp::eq(kind, ResponsesTurnKind::ToolOutput),
        ResponsesTurnRole::Tool,
        user_route,
    )
}

/// Accept a tool-category vocabulary member and project the typed call
/// classification.
pub fn classify_turn_tool_category(
    cold: &V3ActiveTurnColdPolicy,
    category: &str,
) -> Option<RouteToolCallClassification> {
    let accepted = select(cold.tool_category_rows, |row| cmp::eq(row.0, category)).is_some();
    mux::gate_opt(
        accepted,
        RouteToolCallClassification {
            category: category.to_string(),
            name: String::new(),
            snippet: None,
        },
    )
}

fn type_member(rows: &'static [(&'static str, &'static str)], value: &str) -> bool {
    select(rows, |row| cmp::eq(row.0, value)).is_some()
}

pub fn is_image_object_key(cold: &V3ActiveTurnColdPolicy, key: &str) -> bool {
    type_member(cold.image_object_key_rows, key)
}

pub fn is_image_carrier_type(cold: &V3ActiveTurnColdPolicy, type_value: &str) -> bool {
    type_member(cold.image_carrier_type_rows, type_value)
}

pub fn is_text_like_type(cold: &V3ActiveTurnColdPolicy, type_value: &str) -> bool {
    type_member(cold.text_like_type_rows, type_value)
}

pub fn is_user_entry_type(cold: &V3ActiveTurnColdPolicy, type_value: &str) -> bool {
    type_member(cold.user_entry_type_rows, type_value)
}

pub fn is_non_user_output_type(cold: &V3ActiveTurnColdPolicy, type_value: &str) -> bool {
    type_member(cold.non_user_output_type_rows, type_value)
}

/// Resolve a tool-call type spelling to its canonical call name.
pub fn tool_call_type_name(
    cold: &V3ActiveTurnColdPolicy,
    entry_type: &str,
) -> Option<&'static str> {
    select(cold.tool_call_type_name_rows, |row| {
        cmp::eq(row.0, entry_type)
    })
    .map(|row| row.1)
}

fn chip_classify_entry_facts(
    cold: &V3ActiveTurnColdPolicy,
    facts: ActiveTurnFacts,
) -> Result<ActiveTurnVerdict, String> {
    let kind = classify_responses_kind(cold, &facts.type_value);
    let role = classify_responses_role(
        cold,
        kind,
        facts.role_str.as_deref(),
        facts.is_user_entry,
        facts.is_output_text,
    );
    let part_kind = classify_part_kind(
        cold,
        &facts.type_value,
        facts.has_function_call,
        facts.has_function_response,
    );
    let is_tool_call = logic::or(
        cmp::eq(kind, ResponsesTurnKind::ToolCall),
        cmp::eq(part_kind, TurnPartKind::ToolCall),
    );
    let is_tool_output = logic::or(
        cmp::eq(kind, ResponsesTurnKind::ToolOutput),
        cmp::eq(part_kind, TurnPartKind::ToolOutput),
    );
    let is_image = logic::or(
        cmp::eq(kind, ResponsesTurnKind::Image),
        cmp::eq(part_kind, TurnPartKind::Image),
    );
    Ok(ActiveTurnVerdict {
        kind,
        role,
        part_kind,
        is_tool_call,
        is_tool_output,
        is_image,
    })
}

fn chip_derive_turn_flags(
    _cold: &V3ActiveTurnColdPolicy,
    verdict: ActiveTurnVerdict,
) -> Result<ActiveTurnSignalFlags, String> {
    Ok(ActiveTurnSignalFlags {
        latest_is_user: cmp::eq(verdict.role, ResponsesTurnRole::User),
        has_tool_output: verdict.is_tool_output,
        has_tool_call: verdict.is_tool_call,
        has_image: verdict.is_image,
    })
}

#[compile_chips(typed)]
pub fn v3_route_active_turn_signals_circuit(
) -> impl CompositeChip<V3ActiveTurnColdPolicy, ActiveTurnFacts, ActiveTurnSignalFlags> {
    StaticChain::bind_chips(
        "routecodex.v3.route.active_turn_signals",
        "active-turn-facts",
        "active-turn-signal-flags",
        [
            Chip::new(
                "classify_entry_facts",
                "active-turn-facts",
                "active-turn-verdict",
                Effect::Pure,
                chip_classify_entry_facts,
            ),
            Chip::new(
                "derive_turn_flags",
                "active-turn-verdict",
                "active-turn-signal-flags",
                Effect::Pure,
                chip_derive_turn_flags,
            ),
        ],
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn responses_kind_table_preserves_existing_classification() {
        let cold = &DEFAULT_ACTIVE_TURN_COLD_POLICY;
        assert_eq!(
            classify_responses_kind(cold, "image"),
            ResponsesTurnKind::Image
        );
        assert_eq!(
            classify_responses_kind(cold, "input_image"),
            ResponsesTurnKind::Image
        );
        assert_eq!(
            classify_responses_kind(cold, "function_call"),
            ResponsesTurnKind::ToolCall
        );
        assert_eq!(
            classify_responses_kind(cold, "function_call_output"),
            ResponsesTurnKind::ToolOutput
        );
        assert_eq!(
            classify_responses_kind(cold, "text"),
            ResponsesTurnKind::Text
        );
        assert_eq!(
            classify_responses_kind(cold, "compaction"),
            ResponsesTurnKind::Compaction
        );
        assert_eq!(
            classify_responses_kind(cold, "reasoning"),
            ResponsesTurnKind::Reasoning
        );
        assert_eq!(
            classify_responses_kind(cold, "unknown_kind"),
            ResponsesTurnKind::Other
        );
    }

    #[test]
    fn part_kind_table_preserves_existing_classification() {
        let cold = &DEFAULT_ACTIVE_TURN_COLD_POLICY;
        assert_eq!(
            classify_part_kind(cold, "tool_call", false, false),
            TurnPartKind::ToolCall
        );
        assert_eq!(
            classify_part_kind(cold, "tool_use", false, false),
            TurnPartKind::ToolCall
        );
        assert_eq!(
            classify_part_kind(cold, "tool_result", false, false),
            TurnPartKind::ToolOutput
        );
        assert_eq!(
            classify_part_kind(cold, "function_response", false, false),
            TurnPartKind::ToolOutput
        );
        assert_eq!(
            classify_part_kind(cold, "unknown", true, false),
            TurnPartKind::ToolCall
        );
        assert_eq!(
            classify_part_kind(cold, "unknown", false, true),
            TurnPartKind::ToolOutput
        );
        assert_eq!(
            classify_part_kind(cold, "unknown_image", false, false),
            TurnPartKind::Image
        );
        assert_eq!(
            classify_part_kind(cold, "unknown", false, false),
            TurnPartKind::Text
        );
    }

    #[test]
    fn responses_role_table_preserves_existing_classification() {
        let cold = &DEFAULT_ACTIVE_TURN_COLD_POLICY;
        assert_eq!(
            classify_responses_role(cold, ResponsesTurnKind::ToolOutput, None, false, false),
            ResponsesTurnRole::Tool
        );
        assert_eq!(
            classify_responses_role(cold, ResponsesTurnKind::Text, None, true, false),
            ResponsesTurnRole::User
        );
        assert_eq!(
            classify_responses_role(
                cold,
                ResponsesTurnKind::Text,
                Some("assistant"),
                false,
                false
            ),
            ResponsesTurnRole::Assistant
        );
        assert_eq!(
            classify_responses_role(cold, ResponsesTurnKind::Text, None, false, true),
            ResponsesTurnRole::Assistant
        );
        assert_eq!(
            classify_responses_role(cold, ResponsesTurnKind::ToolCall, None, false, false),
            ResponsesTurnRole::Assistant
        );
        assert_eq!(
            classify_responses_role(cold, ResponsesTurnKind::Reasoning, None, false, false),
            ResponsesTurnRole::Assistant
        );
        assert_eq!(
            classify_responses_role(cold, ResponsesTurnKind::Text, None, false, false),
            ResponsesTurnRole::Other
        );
    }

    #[test]
    fn tool_category_whitelist_matches_existing_vocabulary() {
        let cold = &DEFAULT_ACTIVE_TURN_COLD_POLICY;
        for category in ["thinking", "coding", "search", "websearch", "other"] {
            let classification = classify_turn_tool_category(cold, category);
            assert!(classification.is_some());
            assert_eq!(classification.unwrap().category, category);
        }
        assert!(classify_turn_tool_category(cold, "nope").is_none());
    }

    #[test]
    fn image_and_user_entry_membership_tables_cover_existing_lists() {
        let cold = &DEFAULT_ACTIVE_TURN_COLD_POLICY;
        assert!(is_image_object_key(cold, "image_url"));
        assert!(is_image_object_key(cold, "inlineData"));
        assert!(!is_image_object_key(cold, "text"));
        assert!(is_image_carrier_type(cold, "tool_result"));
        assert!(is_image_carrier_type(cold, "function_call_output"));
        assert!(!is_image_carrier_type(cold, "text"));
        assert!(is_text_like_type(cold, "input_text"));
        assert!(!is_text_like_type(cold, "tool_output"));
        assert!(is_user_entry_type(cold, "image"));
        assert!(!is_user_entry_type(cold, "tool_result"));
        assert!(is_non_user_output_type(cold, "tool_call_output"));
        assert!(!is_non_user_output_type(cold, "text"));
        assert_eq!(
            tool_call_type_name(cold, "web_search_call"),
            Some("web_search")
        );
        assert_eq!(tool_call_type_name(cold, "other_call"), None);
    }

    #[test]
    fn circuit_classifies_a_tool_call_entry_into_signal_flags() {
        let cold = &DEFAULT_ACTIVE_TURN_COLD_POLICY;
        let circuit = v3_route_active_turn_signals_circuit();
        let facts = ActiveTurnFacts {
            role_str: None,
            type_value: "function_call".to_string(),
            has_function_call: false,
            has_function_response: false,
            is_user_entry: false,
            is_output_text: false,
        };
        let flags = circuit
            .run(cold, facts)
            .expect("circuit must classify the entry");
        assert!(flags.has_tool_call);
        assert!(!flags.has_tool_output);
        assert!(!flags.has_image);
        assert!(!flags.latest_is_user);
    }

    #[test]
    fn circuit_classifies_a_user_image_entry_into_signal_flags() {
        let cold = &DEFAULT_ACTIVE_TURN_COLD_POLICY;
        let circuit = v3_route_active_turn_signals_circuit();
        let facts = ActiveTurnFacts {
            role_str: Some("user".to_string()),
            type_value: "image".to_string(),
            has_function_call: false,
            has_function_response: false,
            is_user_entry: true,
            is_output_text: false,
        };
        let flags = circuit
            .run(cold, facts)
            .expect("circuit must classify the entry");
        assert!(flags.has_image);
        assert!(flags.latest_is_user);
        assert!(!flags.has_tool_call);
    }
}
