// feature_id: v3.route_classifier_local_owner
mod active_turn;
pub mod active_turn_signals_chip;
mod policy;
mod route;
mod shell;
mod tools;

pub use active_turn::{
    build_v3_current_turn_route_facts, build_v3_current_turn_route_facts_from_value,
    is_chat_user_entry, is_gemini_user_entry, is_responses_user_entry,
    is_v3_inline_image_reference, project_responses_entries_from_array,
    project_v3_current_turn_entries_from_value, ChatTurnEntry, ChatTurnRole, GeminiTurnEntry,
    GeminiTurnRole, ResponsesTurnEntry, ResponsesTurnKind, ResponsesTurnRole, TurnPart,
    TurnPartKind, V3CurrentTurnEntries, V3CurrentTurnSignals,
};
pub use policy::{
    evaluate_v3_route_policies, V3RouteCondition, V3RoutePolicy, V3RoutePolicyAction,
    V3RoutePolicyEvaluationError, V3RouteTurnObservation,
};
pub use route::{
    classify_route, classify_route_with_table, RouteClassification, RouteClassifierInput,
    V3CurrentTurnRouteFacts, V3RouteClassifierColdTable, V3RouteSignalPredicate,
    V3RouteSignalRuleRow, V3RouteTurnFactsHot, DEFAULT_ROUTE, DEFAULT_ROUTE_CLASSIFIER_COLD_TABLE,
    DEFAULT_ROUTE_SIGNAL_RULES, DEFAULT_TOOL_CATEGORY_VOCABULARY, ROUTE_PRIORITY,
};

pub use tools::{classify_tool_call, RouteToolCallClassification};

pub(crate) fn contains_str(table: &[&str], value: &str) -> bool {
    table.iter().any(|row| *row == value)
}

#[cfg(test)]
mod tests;
