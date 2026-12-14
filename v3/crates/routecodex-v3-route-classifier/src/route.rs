use routecodex_v3_fsm::{matching, ordered};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct V3CurrentTurnRouteFacts {
    /// Typed facts are the only input to route classification. This type must
    /// not expose request/response payload or metadata carriers.
    pub reached_long_context: bool,
    pub is_compaction: bool,
    pub has_image_attachment: bool,
    pub latest_message_from_user: bool,
    pub has_current_turn_tool_output: bool,
    pub has_current_turn_tool_execution_error: bool,
    pub last_assistant_tool_category: Option<String>,
    /// Every independent tool category observed in the current turn. A turn
    /// can contain several calls; route classification must keep all real
    /// matches so a later lower-priority call cannot shadow an earlier one.
    /// Empty means "no full set was supplied" and the single
    /// `last_assistant_tool_category` is used as a legacy fallback.
    pub current_turn_tool_categories: Vec<String>,
    pub has_background_keyword: bool,
    pub current_user_text: String,
}

pub type RouteClassifierInput = V3CurrentTurnRouteFacts;

pub const DEFAULT_ROUTE: &str = "default";

pub const ROUTE_PRIORITY: [&str; 8] = [
    "compact",
    "multimodal",
    "longcontext",
    "coding",
    "thinking",
    "search",
    "tools",
    DEFAULT_ROUTE,
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RouteClassification {
    pub route_name: String,
    pub reasoning: String,
    pub candidates: Vec<String>,
    pub required_capabilities: Vec<String>,
}

impl Default for RouteClassification {
    fn default() -> Self {
        Self {
            route_name: DEFAULT_ROUTE.to_string(),
            reasoning: "default:route-selected".to_string(),
            candidates: vec![DEFAULT_ROUTE.to_string()],
            required_capabilities: Vec::new(),
        }
    }
}

pub fn classify_route(input: &V3CurrentTurnRouteFacts) -> RouteClassification {
    let thinking_from_user = input.latest_message_from_user;
    let continuation = !input.latest_message_from_user && input.has_current_turn_tool_output;
    let categories: Vec<&str> = if input.current_turn_tool_categories.is_empty() {
        input
            .last_assistant_tool_category
            .iter()
            .map(String::as_str)
            .collect()
    } else {
        input
            .current_turn_tool_categories
            .iter()
            .map(String::as_str)
            .collect()
    };
    let has_category = |category: &str| categories.contains(&category);
    let thinking_continuation = continuation && has_category("thinking");
    let coding_continuation = continuation && has_category("coding");
    let search_continuation = continuation && has_category("search");
    let other_tool_continuation = continuation && has_category("other");
    let unknown_tool_continuation = continuation && categories.is_empty();

    let evaluation = [
        ("compact", input.is_compaction, "compact:registered-ingress"),
        ("compact", input.is_compaction, "compact:request-purpose"),
        (
            "multimodal",
            input.has_image_attachment,
            "multimodal:metadata-attachment",
        ),
        (
            "longcontext",
            input.reached_long_context,
            "longcontext:token-threshold",
        ),
        ("coding", coding_continuation, "coding:last-tool-coding"),
        (
            "thinking",
            thinking_continuation,
            "thinking:last-tool-thinking",
        ),
        ("thinking", thinking_from_user, "thinking:user-input"),
        ("search", search_continuation, "search:last-tool-search"),
        ("tools", other_tool_continuation, "tools:last-tool-other"),
        (
            "tools",
            unknown_tool_continuation,
            "tools:tool-request-detected",
        ),
    ];

    // A route may contribute multiple reasons but appears only once in the
    // candidate list. Compaction retains the other signals for diagnostics.
    let mut candidates = matching(&ROUTE_PRIORITY, |route| {
        ordered(&evaluation, |(name, triggered, _)| {
            name == route && *triggered
        })
        .is_some()
    })
    .map(|route| (*route).to_owned())
    .collect::<Vec<_>>();
    let Some(route_name) = candidates.first().cloned() else {
        return RouteClassification::default();
    };
    let reasoning = candidates
        .iter()
        .flat_map(|route| {
            matching(&evaluation, move |(name, triggered, _)| {
                *name == route && *triggered
            })
            .map(|(_, _, reason)| *reason)
        })
        .collect::<Vec<_>>()
        .join("|");
    if input.is_compaction {
        candidates.truncate(1);
    }
    candidates.push(DEFAULT_ROUTE.to_owned());
    RouteClassification {
        route_name,
        reasoning,
        candidates,
        required_capabilities: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn route_priority_keeps_longcontext_between_multimodal_and_coding() {
        assert_eq!(
            ROUTE_PRIORITY,
            [
                "compact",
                "multimodal",
                "longcontext",
                "coding",
                "thinking",
                "search",
                "tools",
                DEFAULT_ROUTE,
            ]
        );
    }
}
