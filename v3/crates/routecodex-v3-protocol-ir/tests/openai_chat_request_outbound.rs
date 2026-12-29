use routecodex_v3_protocol_ir::openai_chat_request_outbound::project_openai_chat_request_from_chat_canonical;
use serde_json::{json, Value};

fn project(
    payload: &Value,
) -> (
    Value,
    Vec<routecodex_v3_protocol_ir::outbound_projection::OutboundProjectionDrop>,
) {
    project_openai_chat_request_from_chat_canonical(payload)
        .unwrap_or_else(|error| panic!("chat request projection failed: {error}"))
}

#[test]
fn rejects_payload_without_messages_array() {
    let error = project_openai_chat_request_from_chat_canonical(&json!({"model": "gpt-4.1"}))
        .expect_err("missing messages must fail fast");
    assert_eq!(
        error,
        "OpenAI Chat provider wire requires Chat canonical messages"
    );
}

#[test]
fn projects_instructions_reasoning_limits_roles_and_content_parts() {
    let payload = json!({
        "model": "gpt-4.1",
        "instructions": "  Be brief.  ",
        "reasoning": {"effort": "High"},
        "max_output_tokens": 321,
        "messages": [
            {"role": "developer", "content": "Base."},
            {
                "role": "user",
                "content": [
                    {"type": "input_text", "text": "hello"},
                    {"type": "input_image", "image_url": "https://example.com/a.png"},
                    {"type": "commentary", "text": "note"}
                ]
            }
        ]
    });
    let (projected, drops) = project(&payload);
    assert!(drops.is_empty(), "{drops:?}");
    assert_eq!(projected["reasoning_effort"], "high");
    assert_eq!(projected["max_completion_tokens"], 321);
    assert!(projected.get("reasoning").is_none());
    assert!(projected.get("max_output_tokens").is_none());
    assert!(projected.get("instructions").is_none());
    assert_eq!(projected["messages"][0]["role"], "system");
    assert_eq!(projected["messages"][0]["content"], "Base.\n\nBe brief.");
    let parts = projected["messages"][1]["content"]
        .as_array()
        .expect("user content parts");
    assert_eq!(parts[0]["type"], "text");
    assert_eq!(parts[1]["type"], "image_url");
    assert_eq!(parts[1]["image_url"]["url"], "https://example.com/a.png");
    assert_eq!(parts[2]["type"], "text");
}

#[test]
fn inserts_or_merges_instructions_into_system_slot_once() {
    let inserted = project(&json!({
        "instructions": "Only once.",
        "messages": [{"role": "user", "content": "hi"}]
    }))
    .0;
    assert_eq!(
        inserted["messages"][0],
        json!({"role": "system", "content": "Only once."})
    );
    assert_eq!(inserted["messages"][1]["content"], "hi");

    let already_visible = project(&json!({
        "instructions": "Rule.",
        "messages": [{"role": "system", "content": "Rule."}]
    }))
    .0;
    assert_eq!(already_visible["messages"].as_array().unwrap().len(), 1);
    assert_eq!(already_visible["messages"][0]["content"], "Rule.");

    let merged_into_empty = project(&json!({
        "instructions": "Rule.",
        "messages": [{"role": "system", "content": ""}]
    }))
    .0;
    assert_eq!(merged_into_empty["messages"][0]["content"], "Rule.");
}

#[test]
fn consumes_chat_extensions_and_gemini_native_residual_fields() {
    let payload = json!({
        "messages": [
            {"role": "system", "content": "sys", "routecodex_chat_extension": {"x": 1}},
            {
                "role": "user",
                "content": [{
                    "type": "input_text",
                    "text": "hi",
                    "routecodex_chat_extension": {
                        "gemini_native_fields": [{
                            "fields": {"cache_control": {"type": "ephemeral"}}
                        }]
                    }
                }]
            },
            {
                "role": "assistant",
                "content": "calling",
                "tool_calls": [{
                    "id": "c1",
                    "type": "function",
                    "function": {"name": "lookup", "arguments": "{}"},
                    "routecodex_chat_extension": {"x": 1}
                }]
            },
            {
                "role": "tool",
                "tool_call_id": "c1",
                "content": [{"type": "text", "text": "payload"}],
                "routecodex_chat_extension": {
                    "gemini_native_fields": [{
                        "bindings": [{
                            "encoding": "json_text",
                            "source_path": ["functionResponse", "response"],
                            "canonical_path": ["content", "0", "text"]
                        }]
                    }]
                }
            }
        ]
    });
    let (projected, drops) = project(&payload);
    assert!(drops.is_empty(), "{drops:?}");
    let messages = projected["messages"].as_array().expect("messages");
    for message in messages {
        assert!(message.get("routecodex_chat_extension").is_none());
    }
    let part = &messages[1]["content"][0];
    assert_eq!(part["type"], "text");
    assert_eq!(part["cache_control"], json!({"type": "ephemeral"}));
    assert!(part.get("routecodex_chat_extension").is_none());
    assert!(messages[2]["tool_calls"][0]
        .get("routecodex_chat_extension")
        .is_none());
    assert_eq!(messages[3]["content"], "payload");
}

#[test]
fn harvests_tool_result_media_after_tool_result_group() {
    let payload = json!({
        "messages": [
            {"role": "user", "content": "start"},
            {
                "role": "tool",
                "tool_call_id": "c1",
                "content": [
                    {"type": "text", "text": "ok1"},
                    {"type": "image_url", "image_url": {"url": "https://img/1"}}
                ]
            },
            {
                "role": "tool",
                "tool_call_id": "c2",
                "content": [
                    {"type": "file", "file": {"file_id": "f1"}},
                    {"type": "text", "text": "ok2"}
                ]
            },
            {"role": "assistant", "content": "after"}
        ]
    });
    let (projected, drops) = project(&payload);
    assert!(drops.is_empty(), "{drops:?}");
    let messages = projected["messages"].as_array().expect("messages");
    assert_eq!(messages.len(), 5);
    assert_eq!(
        messages[1]["content"],
        json!([{"type": "text", "text": "ok1"}])
    );
    assert_eq!(
        messages[2]["content"],
        json!([{"type": "text", "text": "ok2"}])
    );
    assert_eq!(
        messages[3],
        json!({
            "role": "user",
            "content": [
                {"type": "image_url", "image_url": {"url": "https://img/1"}},
                {"type": "file", "file": {"file_id": "f1"}}
            ]
        })
    );
    assert_eq!(messages[4]["content"], "after");

    let trailing = project(&json!({
        "messages": [{
            "role": "tool",
            "tool_call_id": "c1",
            "content": [{"type": "image_url", "image_url": {"url": "https://img/2"}}]
        }]
    }))
    .0;
    let messages = trailing["messages"].as_array().expect("messages");
    assert_eq!(messages.len(), 2);
    assert_eq!(messages[0]["content"], json!([]));
    assert_eq!(
        messages[1],
        json!({
            "role": "user",
            "content": [{"type": "image_url", "image_url": {"url": "https://img/2"}}]
        })
    );
}

#[test]
fn records_and_removes_unrepresentable_fields_and_native_search_items() {
    let payload = json!({
        "messages": [
            {
                "role": "assistant",
                "content": "hi",
                "tool_calls": [{
                    "id": "c1",
                    "type": "function",
                    "function": {"name": "f", "arguments": "{}"},
                    "thought_signature": "sig"
                }]
            },
            {
                "role": "tool",
                "tool_call_id": "c1",
                "content": "ok",
                "routecodex_chat_extension": {
                    "responses_tool_output_extra_fields": {"extra": true}
                }
            },
            {
                "role": "user",
                "content": "q",
                "routecodex_chat_extension": {
                    "responses_native_search_item": {"type": "web_search_call"}
                }
            }
        ]
    });
    let (projected, drops) = project(&payload);
    let rows = drops
        .iter()
        .map(|drop| {
            (
                drop.target_protocol.as_str(),
                drop.json_path.as_str(),
                drop.reason.as_str(),
                drop.drop_site.as_str(),
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(
        rows,
        vec![
            (
                "openai_chat",
                "$.messages[0].tool_calls[0].thought_signature",
                "unmapped_target_protocol_field_unrepresentable",
                "project_outbound_payload_for_target_protocol_inner_with_drops",
            ),
            (
                "openai_chat",
                "$.messages[1].routecodex_chat_extension.responses_tool_output_extra_fields",
                "unmapped_target_protocol_field_unrepresentable",
                "project_outbound_payload_for_target_protocol_inner_with_drops",
            ),
            (
                "openai_chat",
                "$.messages[2].routecodex_chat_extension.responses_native_search_item",
                "unmapped_target_protocol_field_unrepresentable",
                "apply_outbound_projection_transforms",
            ),
        ]
    );
    assert_eq!(drops[0].canonical_value, json!("sig"));
    assert_eq!(drops[1].canonical_value, json!({"extra": true}));
    assert_eq!(drops[2].canonical_value, json!({"type": "web_search_call"}));
    let messages = projected["messages"].as_array().expect("messages");
    assert_eq!(messages.len(), 2);
    assert!(messages[0]["tool_calls"][0]
        .get("thought_signature")
        .is_none());
    assert!(messages[1].get("routecodex_chat_extension").is_none());
}

#[test]
fn projects_provider_tools_stream_usage_option_and_tool_choice_name() {
    let payload = json!({
        "model": "m",
        "stream": true,
        "messages": [{"role": "user", "content": "hi"}],
        "tools": [
            {"type": "function", "function": {"name": "lookup", "parameters": {"type": "object"}}},
            {"type": "web_search"}
        ],
        "tool_choice": {"type": "function", "name": "lookup"}
    });
    let (projected, drops) = project(&payload);
    assert_eq!(projected["stream_options"], json!({"include_usage": true}));
    assert_eq!(
        projected["tool_choice"],
        json!({"type": "function", "function": {"name": "lookup"}})
    );
    let tools = projected["tools"].as_array().expect("tools");
    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0]["function"]["name"], "lookup");
    assert_eq!(drops.len(), 1);
    // Namespace identity projection re-emits declared tools after the kept
    // declarations, so the omitted hosted search declaration sits at index 0
    // on the provider-wire projection input.
    assert_eq!(drops[0].json_path, "$.tools[0]");
    assert_eq!(
        drops[0].drop_site,
        "project_openai_chat_provider_tools_with_drops"
    );
}

#[test]
fn applies_reasoning_policies_and_client_metadata_projection() {
    let payload = json!({
        "reasoning_summary_policy": "concise",
        "reasoning_context_policy": "current_turn",
        "client_metadata": {"user_id": "u1", "unknown_key": "v"},
        "messages": [{"role": "user", "content": "hi"}]
    });
    let (projected, drops) = project(&payload);
    assert_eq!(projected["reasoning_effort"], "low");
    assert!(projected.get("reasoning_summary_policy").is_none());
    assert!(projected.get("reasoning_context_policy").is_none());
    assert_eq!(projected["metadata"], json!({"user_id": "u1"}));
    assert!(projected.get("client_metadata").is_none());
    assert_eq!(drops.len(), 1);
    assert_eq!(drops[0].json_path, "$.client_metadata.unknown_key");
    assert_eq!(
        drops[0].drop_site,
        "project_openai_client_metadata_to_metadata"
    );
}
