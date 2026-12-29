use serde_json::{Map, Value};

pub const TOOL_THINKING_RESPONSE_FIELDS: &[(&str, bool)] = &[
    ("reason", true),
    ("goal_alignment_confidence", true),
    ("model_id", true),
];

pub fn tool_thinking_response_fields(
    wrapper: &Map<String, Value>,
) -> impl Iterator<Item = (String, Value)> + '_ {
    routecodex_v3_config::table_fsm::matching_map(
        TOOL_THINKING_RESPONSE_FIELDS,
        |&(key, enabled)| {
            enabled.then(|| {
                wrapper
                    .get(key)
                    .map(|value| (key.to_owned(), value.clone()))
            })?
        },
    )
}

/// The complete registered custom wrapper boundary. Unknown business fields
/// make the whole value opaque; they never authorize an inner-input inverse.
pub fn recognized_v3_custom_tool_wrapper_input(wrapper: &Map<String, Value>) -> Option<&str> {
    if wrapper.keys().any(|key| {
        key != "input"
            && routecodex_v3_config::table_fsm::select(
                TOOL_THINKING_RESPONSE_FIELDS,
                |&(field, enabled)| enabled && field == key,
            )
            .is_none()
    }) {
        return None;
    }
    wrapper.get("input")?.as_str()
}

pub fn tool_thinking_response_field_names() -> &'static [(&'static str, bool)] {
    TOOL_THINKING_RESPONSE_FIELDS
}
