use routecodex_v3_fsm::{matching, ordered, position};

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
    /// Every independent tool category observed in the current turn.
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3RouteSignalPredicate {
    IsCompaction,
    HasImageAttachment,
    ReachedLongContext,
    LatestFromUser,
    ToolContinuationCategory(u8),
    ToolContinuationEmptyCategory,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct V3RouteSignalRuleRow<'a> {
    pub route_name: &'a str,
    pub predicate: V3RouteSignalPredicate,
    pub reason: &'a str,
}

#[derive(Debug, Clone, Copy)]
pub struct V3RouteClassifierColdTable<'a> {
    pub priority_order: &'a [&'a str],
    pub tool_category_vocabulary: &'a [&'a str],
    pub signal_rules: &'a [V3RouteSignalRuleRow<'a>],
    pub default_route: &'a str,
    pub default_reason: &'a str,
    pub compaction_route: &'a str,
    pub truncate_candidates_on_compaction: bool,
}

/// Compact `<= 16B` zero-copy hot facts for `route.classify_and_hit`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct V3RouteTurnFactsHot {
    pub tool_category_mask: u16,
    pub has_any_tool_category: bool,
    pub reached_long_context: bool,
    pub is_compaction: bool,
    pub has_image_attachment: bool,
    pub latest_message_from_user: bool,
    pub has_current_turn_tool_output: bool,
    pub has_current_turn_tool_execution_error: bool,
    pub has_background_keyword: bool,
}

const _: () = assert!(std::mem::size_of::<V3RouteTurnFactsHot>() <= 128);

impl V3RouteTurnFactsHot {
    pub fn from_turn_facts(
        facts: &V3CurrentTurnRouteFacts,
        cold: &V3RouteClassifierColdTable<'_>,
    ) -> Self {
        let mut mask = 0u16;
        let mut any_cat = false;
        let encode_cat = |cat: &str, mask_out: &mut u16, any_out: &mut bool| {
            *any_out = true;
            if let Some(slot) = position(cold.tool_category_vocabulary, |known| *known == cat) {
                if slot < 16 {
                    *mask_out |= 1u16 << slot;
                }
            }
        };
        if facts.current_turn_tool_categories.is_empty() {
            if let Some(single) = facts.last_assistant_tool_category.as_deref() {
                encode_cat(single, &mut mask, &mut any_cat);
            }
        } else {
            for cat in &facts.current_turn_tool_categories {
                encode_cat(cat.as_str(), &mut mask, &mut any_cat);
            }
        }
        Self {
            tool_category_mask: mask,
            has_any_tool_category: any_cat,
            reached_long_context: facts.reached_long_context,
            is_compaction: facts.is_compaction,
            has_image_attachment: facts.has_image_attachment,
            latest_message_from_user: facts.latest_message_from_user,
            has_current_turn_tool_output: facts.has_current_turn_tool_output,
            has_current_turn_tool_execution_error: facts.has_current_turn_tool_execution_error,
            has_background_keyword: facts.has_background_keyword,
        }
    }

    pub const fn matches_predicate(self, predicate: V3RouteSignalPredicate) -> bool {
        let continuation = !self.latest_message_from_user && self.has_current_turn_tool_output;
        match predicate {
            V3RouteSignalPredicate::IsCompaction => self.is_compaction,
            V3RouteSignalPredicate::HasImageAttachment => self.has_image_attachment,
            V3RouteSignalPredicate::ReachedLongContext => self.reached_long_context,
            V3RouteSignalPredicate::LatestFromUser => self.latest_message_from_user,
            V3RouteSignalPredicate::ToolContinuationCategory(slot) => {
                continuation && slot < 16 && (self.tool_category_mask & (1u16 << slot)) != 0
            }
            V3RouteSignalPredicate::ToolContinuationEmptyCategory => {
                continuation && !self.has_any_tool_category
            }
        }
    }
}

pub const DEFAULT_TOOL_CATEGORY_VOCABULARY: &[&str] = &["coding", "thinking", "search", "other"];

// @table:decisions object=RouteClassifierSignals module=route-classifier
pub const DEFAULT_ROUTE_SIGNAL_RULES: &[V3RouteSignalRuleRow<'static>] = &[
    V3RouteSignalRuleRow {
        route_name: "compact",
        predicate: V3RouteSignalPredicate::IsCompaction,
        reason: "compact:registered-ingress",
    },
    V3RouteSignalRuleRow {
        route_name: "compact",
        predicate: V3RouteSignalPredicate::IsCompaction,
        reason: "compact:request-purpose",
    },
    V3RouteSignalRuleRow {
        route_name: "multimodal",
        predicate: V3RouteSignalPredicate::HasImageAttachment,
        reason: "multimodal:metadata-attachment",
    },
    V3RouteSignalRuleRow {
        route_name: "longcontext",
        predicate: V3RouteSignalPredicate::ReachedLongContext,
        reason: "longcontext:token-threshold",
    },
    V3RouteSignalRuleRow {
        route_name: "coding",
        predicate: V3RouteSignalPredicate::ToolContinuationCategory(0),
        reason: "coding:last-tool-coding",
    },
    V3RouteSignalRuleRow {
        route_name: "thinking",
        predicate: V3RouteSignalPredicate::ToolContinuationCategory(1),
        reason: "thinking:last-tool-thinking",
    },
    V3RouteSignalRuleRow {
        route_name: "thinking",
        predicate: V3RouteSignalPredicate::LatestFromUser,
        reason: "thinking:user-input",
    },
    V3RouteSignalRuleRow {
        route_name: "search",
        predicate: V3RouteSignalPredicate::ToolContinuationCategory(2),
        reason: "search:last-tool-search",
    },
    V3RouteSignalRuleRow {
        route_name: "tools",
        predicate: V3RouteSignalPredicate::ToolContinuationCategory(3),
        reason: "tools:last-tool-other",
    },
    V3RouteSignalRuleRow {
        route_name: "tools",
        predicate: V3RouteSignalPredicate::ToolContinuationEmptyCategory,
        reason: "tools:tool-request-detected",
    },
];

pub const DEFAULT_ROUTE_CLASSIFIER_COLD_TABLE: V3RouteClassifierColdTable<'static> =
    V3RouteClassifierColdTable {
        priority_order: &ROUTE_PRIORITY,
        tool_category_vocabulary: DEFAULT_TOOL_CATEGORY_VOCABULARY,
        signal_rules: DEFAULT_ROUTE_SIGNAL_RULES,
        default_route: DEFAULT_ROUTE,
        default_reason: "default:route-selected",
        compaction_route: "compact",
        truncate_candidates_on_compaction: true,
    };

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

pub fn classify_route_with_table(
    cold: &V3RouteClassifierColdTable<'_>,
    hot: V3RouteTurnFactsHot,
) -> RouteClassification {
    let mut candidates = matching(cold.priority_order, |route| {
        *route != cold.default_route
            && ordered(cold.signal_rules, |row| {
                row.route_name == *route && hot.matches_predicate(row.predicate)
            })
            .is_some()
    })
    .map(|route| (*route).to_owned())
    .collect::<Vec<_>>();
    let Some(route_name) = candidates.first().cloned() else {
        return RouteClassification {
            route_name: cold.default_route.to_owned(),
            reasoning: cold.default_reason.to_owned(),
            candidates: vec![cold.default_route.to_owned()],
            required_capabilities: Vec::new(),
        };
    };
    let reasoning = candidates
        .iter()
        .flat_map(|route| {
            matching(cold.signal_rules, move |row| {
                row.route_name == route && hot.matches_predicate(row.predicate)
            })
            .map(|row| row.reason)
        })
        .collect::<Vec<_>>()
        .join("|");
    if cold.truncate_candidates_on_compaction && route_name == cold.compaction_route {
        candidates.truncate(1);
    }
    candidates.push(cold.default_route.to_owned());
    RouteClassification {
        route_name,
        reasoning,
        candidates,
        required_capabilities: Vec::new(),
    }
}

pub fn classify_route(input: &V3CurrentTurnRouteFacts) -> RouteClassification {
    let cold = &DEFAULT_ROUTE_CLASSIFIER_COLD_TABLE;
    let hot = V3RouteTurnFactsHot::from_turn_facts(input, cold);
    classify_route_with_table(cold, hot)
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

    #[test]
    fn swapping_cold_table_flips_route_priority_without_code_changes() {
        let custom_priority: &[&str] = &["longcontext", "multimodal", "thinking", "default"];
        let swapped = V3RouteClassifierColdTable {
            priority_order: custom_priority,
            ..DEFAULT_ROUTE_CLASSIFIER_COLD_TABLE
        };
        let facts = V3CurrentTurnRouteFacts {
            has_image_attachment: true,
            reached_long_context: true,
            latest_message_from_user: true,
            ..V3CurrentTurnRouteFacts::default()
        };
        let default_res = classify_route(&facts);
        let swapped_res = classify_route_with_table(
            &swapped,
            V3RouteTurnFactsHot::from_turn_facts(&facts, &swapped),
        );
        assert_eq!(default_res.route_name, "multimodal");
        assert_eq!(swapped_res.route_name, "longcontext");
        assert!(std::mem::size_of::<V3RouteTurnFactsHot>() <= 128);
    }
}
