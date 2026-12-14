use routecodex_v3_route_classifier::{
    build_v3_current_turn_route_facts_from_value, classify_route, classify_tool_call,
    V3CurrentTurnRouteFacts,
};

#[test]
fn active_turn_keeps_named_shell_and_ordinary_tool_signals() {
    let signals = build_v3_current_turn_route_facts_from_value(&serde_json::json!({
        "contents": [
            {"role": "user", "parts": [{"text":"run"}]},
            {"role": "model", "parts": [
                {"functionCall":{"name":"web_search_grep", "args":{"q":"x"}}},
                {"functionCall":{"name":"exec_command", "args":{"cmd":"cat notes"}}},
                {"functionCall":{"name":"calculate_total", "args":{"amount":12}}}
            ]}
        ]
    }));
    let last = signals.last_assistant_tool.unwrap();
    assert_eq!(last.name, "calculate_total");
    let classified = classify_route(&V3CurrentTurnRouteFacts {
        latest_message_from_user: signals.latest_message_from_user,
        has_current_turn_tool_output: signals.has_current_turn_tool_output,
        current_turn_tool_categories: signals.current_turn_tool_categories.clone(),
        last_assistant_tool_category: Some(last.category.clone()),
        ..Default::default()
    });
    assert_eq!(
        (
            last.category,
            signals.current_turn_tool_categories,
            classified.candidates
        ),
        (
            "other".to_owned(),
            vec!["websearch".into(), "thinking".into(), "other".into()],
            vec!["thinking".into(), "tools".into(), "default".into()]
        )
    );
}

#[test]
fn route_priority_keeps_all_matching_reasons_and_respects_compaction() {
    let mut facts = V3CurrentTurnRouteFacts {
        has_current_turn_tool_output: true,
        current_turn_tool_categories: vec!["search".into(), "coding".into(), "thinking".into()],
        ..Default::default()
    };
    let classified = classify_route(&facts);
    assert_eq!(
        classified.candidates,
        ["coding", "thinking", "search", "default"]
    );
    assert_eq!(
        classified.reasoning,
        "coding:last-tool-coding|thinking:last-tool-thinking|search:last-tool-search"
    );
    facts.is_compaction = true;
    let compact = classify_route(&facts);
    assert_eq!(compact.candidates, ["compact", "default"]);
    assert_eq!(
        compact.reasoning,
        format!(
            "compact:registered-ingress|compact:request-purpose|{}",
            classified.reasoning
        )
    );
}

#[test]
fn tool_matches_preserve_overlap_priority_and_shell_operand_requirement() {
    for (name, command, expected) in [
        ("web_search_grep", "", "websearch"),
        ("list-items", "", "search"),
        ("exec_command", "env rg needle", "search"),
        ("exec_command", "env -u TEST cat path", "thinking"),
        ("exec_command", "stdbuf -oL rg needle", "search"),
        ("exec_command", "stdbuf -o L rg needle", "search"),
        ("exec_command", "env --unrecognized rg needle", "other"),
        ("exec_command", "env touch", "other"),
        ("exec_command", "env touch path", "coding"),
        ("exec_command", "cat path | grep token", "thinking"),
    ] {
        let arguments = serde_json::json!({"cmd": command});
        assert_eq!(
            classify_tool_call(name, Some(&arguments)).unwrap().category,
            expected,
            "{name} {command}"
        );
    }
}
