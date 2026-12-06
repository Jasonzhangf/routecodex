use routecodex_v3_runtime::build_v3_router_request_facts_for_entry;
use serde_json::json;

#[test]
fn search_prose_does_not_select_a_hosted_route_or_capability() {
    for text in [
        "Search the web with sources",
        "请搜索今天的新闻",
        "引用来源",
    ] {
        for (protocol, body) in [
            (
                "openai_chat",
                json!({"messages":[{"role":"user","content":text}]}),
            ),
            (
                "responses",
                json!({"input":[{"role":"user","content":text}]}),
            ),
            (
                "gemini",
                json!({"contents":[{"role":"user","parts":[{"text":text}]}]}),
            ),
        ] {
            let original = body.clone();
            let facts = build_v3_router_request_facts_for_entry(&body, protocol, None);
            assert_eq!(
                facts.route_classification.route_name, "thinking",
                "{protocol}: {facts:?}"
            );
            assert!(
                !facts.capabilities.contains("web_search"),
                "{protocol}: {facts:?}"
            );
            assert_eq!(body, original);
        }
    }
}

#[test]
fn explicit_hosted_declaration_and_search_part_are_ordinary_payload() {
    for (protocol, body) in [
        (
            "openai_chat",
            json!({
                "messages":[{"role":"user","content":[{"type":"web_search","query":"today"}]}],
                "tools":[{"type":"web_search"}]
            }),
        ),
        (
            "responses",
            json!({
                "input":[{"role":"user","content":[{"type":"web_search","query":"today"}]}],
                "tools":[{"type":"web_search_preview"}]
            }),
        ),
        (
            "anthropic",
            json!({
                "messages":[{"role":"user","content":[{"type":"web_search","query":"today"}]}],
                "tools":[{"type":"web_search_20260209","name":"web_search"}]
            }),
        ),
    ] {
        let original = body.clone();
        let facts = build_v3_router_request_facts_for_entry(&body, protocol, None);
        assert_eq!(
            facts.route_classification.route_name, "thinking",
            "{protocol}: {facts:?}"
        );
        assert!(
            !facts.capabilities.contains("web_search"),
            "{protocol}: {facts:?}"
        );
        assert_eq!(body, original);
    }
}
