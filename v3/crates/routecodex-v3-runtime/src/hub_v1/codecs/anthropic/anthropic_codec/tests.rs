use super::*;

#[test]
fn input_only_anthropic_projection_omits_unmappable_native_search_history() {
    let search = json!({"type":"web_search_call","id":"ws_native","status":"completed",
        "action":{"type":"search","query":"test"}});
    let (wire, drops) = encode_v3_responses_semantic_as_anthropic_request_with_drops(json!({
        "model":"claude","max_output_tokens":128,
        "input":[
            search.clone(),
            {"type":"message","role":"user","content":"Look it up."},
            {"type":"function_call","call_id":"toolu_lookup","name":"lookup","arguments":"{}"},
            search,
            {"type":"function_call_output","call_id":"ws_native","output":{"type":"web_search_tool_result","content":[]}},
            {"type":"function_call_output","call_id":"toolu_lookup","output":"kept"}
        ]
    }))
    .unwrap();
    assert_eq!(
        wire["messages"],
        json!([
            {"role":"user","content":[{"type":"text","text":"Look it up."}]},
            {"role":"assistant","content":[{"type":"tool_use","id":"toolu_lookup","name":"lookup","input":{}}]},
            {"role":"user","content":[{"type":"tool_result","tool_use_id":"toolu_lookup","content":"kept"}]}
        ])
    );
    let omitted: Vec<_> = drops
        .iter()
        .filter(|drop| drop.target_protocol == "anthropic")
        .map(|drop| drop.json_path.as_str())
        .collect();
    assert_eq!(omitted, ["$.input[0]", "$.input[3]", "$.input[4]"]);
    assert!(encode_v3_responses_semantic_as_anthropic_request(json!({
        "input":[{"type":"function_call_output","call_id":"orphan","output":{"type":"web_search_tool_result"}}]
    })).is_err());
}

#[test]
fn anthropic_native_and_ordinary_history_remains_ordered() {
    let native_search = json!({
        "type": "server_tool_use", "id": "srvtoolu_history", "name": "web_search",
        "input": {"query": "opaque history"}, "opaque_server_field": {"keep": true}
    });
    let native_result = json!({
        "type": "web_search_tool_result", "tool_use_id": "srvtoolu_history",
        "content": [{"type": "web_search_result", "title": "Native", "url": "https://example.test", "encrypted_content": "opaque-result", "opaque_result_field": [7] }],
        "opaque_result_block_field": false
    });
    let ordinary_call = json!({
        "type": "tool_use", "id": "toolu_history", "name": "lookup", "input": {"id": 7}
    });
    let ordinary_result = json!({
        "type": "tool_result", "tool_use_id": "toolu_history", "content": "ok", "is_error": false
    });
    let client = json!({
        "model": "claude", "max_tokens": 128,
        "tools": [{"name": "lookup", "input_schema": {"type": "object"}}],
        "messages": [
            {"role": "user", "content": "first"},
            {"role": "assistant", "content": [native_search, native_result, ordinary_call]},
            {"role": "user", "content": [ordinary_result]},
            {"role": "user", "content": "second"}
        ]
    });
    let canonical = encode_v3_anthropic_request_as_responses_semantic(client).unwrap();
    let chat = crate::hub_v1::responses_openai_codec::build_v3_chat_canonical_request_from_responses_semantic(
        &canonical, V3HubEntryProtocol::Anthropic,
    ).unwrap();
    let wire = encode_v3_responses_semantic_as_anthropic_request(chat).unwrap();
    let blocks = wire["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|message| message.get("content").and_then(Value::as_array))
        .flatten()
        .collect::<Vec<_>>();
    let expected = [
        &native_search,
        &native_result,
        &ordinary_call,
        &ordinary_result,
    ];
    let positions =
        expected.map(|block| blocks.iter().position(|actual| *actual == block).unwrap());
    assert!(positions.windows(2).all(|pair| pair[0] < pair[1]), "{wire}");
}

#[test]
fn anthropic_interleaved_native_history_keeps_source_positions() {
    let first_native = json!({"type":"server_tool_use","id":"srvtoolu_first","name":"web_search","input":{"query":"first"}});
    let first_result = json!({"type":"web_search_tool_result","tool_use_id":"srvtoolu_first","content":[{"type":"web_search_result","encrypted_content":"opaque-first"}]});
    let ordinary_call =
        json!({"type":"tool_use","id":"toolu_between","name":"lookup","input":{"id":1}});
    let second_native = json!({"type":"server_tool_use","id":"srvtoolu_second","name":"web_search","input":{"query":"second"}});
    let second_result = json!({"type":"web_search_tool_result","tool_use_id":"srvtoolu_second","content":[{"type":"web_search_result","encrypted_content":"opaque-second"}]});
    let ordinary_result =
        json!({"type":"tool_result","tool_use_id":"toolu_between","content":"ok"});
    let client = json!({
        "model":"claude", "max_tokens":128,
        "tools":[{"name":"lookup","input_schema":{"type":"object"}}],
        "messages":[
            {"role":"user","content":"history"},
            {"role":"assistant","content":[first_native, first_result, ordinary_call, second_native, second_result]},
            {"role":"user","content":[ordinary_result]},
            {"role":"user","content":"continue"}
        ]
    });
    let canonical = encode_v3_anthropic_request_as_responses_semantic(client).unwrap();
    let chat = crate::hub_v1::responses_openai_codec::build_v3_chat_canonical_request_from_responses_semantic(&canonical, V3HubEntryProtocol::Anthropic).unwrap();
    let wire = encode_v3_responses_semantic_as_anthropic_request(chat).unwrap();
    let blocks = wire["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|message| message["content"].as_array())
        .flatten()
        .collect::<Vec<_>>();
    for expected in [
        first_native,
        first_result,
        ordinary_call,
        second_native,
        second_result,
        ordinary_result,
    ] {
        assert!(
            blocks.contains(&&expected),
            "{expected} missing from {wire}"
        );
    }
    let positions = ["srvtoolu_first", "toolu_between", "srvtoolu_second"].map(|id| {
        blocks
            .iter()
            .position(|block| {
                block["id"].as_str() == Some(id) || block["tool_use_id"].as_str() == Some(id)
            })
            .unwrap()
    });
    assert!(
        positions.windows(2).all(|pair| pair[0] < pair[1]),
        "{positions:?}: {wire}"
    );
}

#[test]
fn anthropic_native_encrypted_result_round_trips_without_text_and_keeps_visible_answer() {
    let response = json!({
        "id": "msg_native", "type": "message", "role": "assistant", "model": "claude",
        "content": [
            {"type": "server_tool_use", "id": "srvtoolu_response", "name": "web_search", "input": {"query": "opaque"}},
            {"type": "web_search_tool_result", "tool_use_id": "srvtoolu_response", "content": [{"type": "web_search_result", "title": "Opaque", "url": "https://example.test", "encrypted_content": "opaque-response-result"}]},
            {"type": "text", "text": "visible answer"}
        ],
        "stop_reason": "end_turn", "usage": {"input_tokens": 1, "output_tokens": 2}
    });
    let context = V3AnthropicResponsesProjectionContext::default().with_native_search_blocks();
    let canonical =
        project_v3_anthropic_message_as_responses_response_with_context(&response, &context)
            .unwrap();
    let projected = crate::hub_v1::project_v3_anthropic_client_response_for_provider(
        &canonical,
        V3HubProviderWireProtocol::Anthropic,
        V3HubTransportIntent::Json,
    )
    .unwrap();
    assert_eq!(projected["content"], response["content"]);
}

#[test]
fn anthropic_response_decoder_does_not_inherit_a_provider_supplied_search_carrier() {
    let native = json!({"id":"msg_foreign","type":"message","role":"assistant","model":"claude",
    "content":[{"type":"text","text":"visible source text"}], "stop_reason":"end_turn",
    "routecodex_chat_extension":{
        "anthropic_native_search_blocks_response":"opaque provider value",
        "ordinary_provider_field":"keep"
    }});
    let context = V3AnthropicResponsesProjectionContext::default().with_native_search_blocks();
    let canonical =
        project_v3_anthropic_message_as_responses_response_with_context(&native, &context).unwrap();
    assert!(!crate::hub_v1::anthropic_response_has_native_search_result(
        &canonical
    ));
    assert_eq!(
        canonical["routecodex_chat_extension"]["ordinary_provider_field"],
        "keep"
    );
    let projected = crate::hub_v1::project_v3_anthropic_client_response_for_provider(
        &canonical,
        V3HubProviderWireProtocol::Anthropic,
        V3HubTransportIntent::Json,
    )
    .unwrap();
    assert_eq!(projected["content"], native["content"]);
}

#[test]
fn unsupported_responses_projection_records_native_search_omission() {
    let response = json!({
        "id": "msg_omit", "type": "message", "role": "assistant", "model": "claude",
        "content": [
            {"type": "server_tool_use", "id": "srvtoolu_omit", "name": "web_search", "input": {"query": "opaque"}},
            {"type": "web_search_tool_result", "tool_use_id": "srvtoolu_omit", "content": [{"type": "web_search_result", "encrypted_content": "opaque"}]},
            {"type": "text", "text": "ordinary answer"}
        ],
        "stop_reason": "end_turn"
    });
    let canonical = project_v3_anthropic_message_as_responses_response(&response).unwrap();
    assert_eq!(
        canonical["output"][0]["content"],
        json!([{"type":"output_text","text":"ordinary answer"}])
    );
    assert!(canonical.get("routecodex_chat_extension").is_none());
}

#[test]
fn chat_canonical_redacted_reasoning_with_tool_history_restores_provider_block() {
    let canonical =
        crate::hub_v1::responses_openai_codec::build_v3_chat_canonical_request_from_responses_payload(
            &json!({
                "model": "claude",
                "tools": [{
                    "type": "function",
                    "name": "lookup",
                    "parameters": {"type": "object"}
                }],
                "input": [
                    {
                        "type": "message",
                        "role": "assistant",
                        "content": [{"type": "output_text", "text": "I will look that up."}]
                    },
                    {
                        "type": "reasoning",
                        "encrypted_content": "native-redacted-data",
                        "routecodex_chat_extension": {
                            "anthropic_reasoning": {
                                "type": "redacted_thinking",
                                "cache_control": {"type": "ephemeral"},
                                "opaque": {"nested": [1, {"leaf": "redacted"}]}
                            }
                        }
                    },
                    {
                        "type": "function_call",
                        "call_id": "call_redacted_history",
                        "name": "lookup",
                        "arguments": "{\"query\":\"p0\"}"
                    },
                    {
                        "type": "function_call_output",
                        "call_id": "call_redacted_history",
                        "output": "42"
                    }
                ]
            }),
        )
        .expect("redacted reasoning plus paired tool history must reach canonical Chat");

    let provider = encode_v3_responses_semantic_as_anthropic_request(canonical)
        .expect("canonical redacted reasoning must restore on the Anthropic wire");
    let content = provider["messages"][0]["content"]
        .as_array()
        .expect("assistant content");
    let redacted = content
        .iter()
        .find(|block| block["type"] == "redacted_thinking")
        .unwrap_or_else(|| {
            panic!("redacted reasoning block was dropped from canonical Chat replay: {provider}")
        });
    assert_eq!(
        redacted,
        &json!({
            "type": "redacted_thinking",
            "data": "native-redacted-data",
            "cache_control": {"type": "ephemeral"},
            "opaque": {"nested": [1, {"leaf": "redacted"}]}
        })
    );
    assert!(
        content
            .iter()
            .any(|block| block["type"] == "tool_use" && block["id"] == "call_redacted_history"),
        "paired tool call must stay adjacent to restored reasoning: {provider}"
    );
}

#[test]
fn anthropic_namespace_tools_expand_to_qualified_children() {
    let object = json!({
        "tools": [{
            "type": "namespace",
            "name": "mcp__mcpx",
            "tools": [{
                "type": "function",
                "name": "workspace",
                "parameters": {"type": "object"}
            }]
        }]
    });
    let tools = responses_tools_for_anthropic_wire(object.as_object().unwrap()).unwrap();
    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0]["name"], "mcp__mcpx__workspace");
    assert_ne!(tools[0]["name"], "mcp__mcpx");
}

#[test]
fn anthropic_empty_namespace_is_omitted_from_provider_tools() {
    let tools = responses_tools_for_anthropic_wire(
        json!({"tools": [{"type": "namespace", "name": "mcp__mcpx", "tools": []}]} )
            .as_object()
            .unwrap(),
    )
    .unwrap();
    assert!(tools.is_empty());
}

#[test]
fn anthropic_namespace_custom_child_is_projected_without_tools_shape_failure() {
    let object = json!({
        "tools": [{
            "type": "namespace",
            "name": "functions",
            "tools": [{
                "type": "namespace",
                "name": "mcp__mcpx",
                "tools": [{
                    "type": "function",
                    "name": "workspace",
                    "parameters": {"type": "object"}
                }]
            }]
        }]
    });
    let tools = responses_tools_for_anthropic_wire(object.as_object().unwrap())
        .expect("custom namespace child must have a legal Anthropic projection");
    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0]["name"], "functions__mcp__mcpx__workspace");
}

#[test]
fn anthropic_namespace_custom_history_uses_the_declared_provider_name() {
    let request = encode_v3_responses_semantic_as_anthropic_request(json!({
        "model": "glm-5.3",
        "messages": [
            {"role": "assistant", "tool_calls": [{"id": "call_exec", "type": "function", "function": {"name": "functions.exec", "arguments": "{\"input\":\"pwd\"}"}}]},
            {"role": "tool", "tool_call_id": "call_exec", "content": "/tmp"}
        ],
        "tools": [{"type": "namespace", "name": "functions", "tools": [
            {"type": "custom", "name": "exec", "format": {"type": "text"}}
        ]}]
    }))
    .expect("declared custom history must project to Anthropic");
    assert_eq!(request["tools"][0]["name"], "functions__exec");
    assert_eq!(
        request["messages"][0]["content"][0]["name"],
        "functions__exec"
    );
    assert_eq!(
        request["messages"][1]["content"][0]["tool_use_id"],
        "call_exec"
    );
}

#[test]
fn anthropic_nested_namespace_custom_history_matches_its_declaration() {
    let request = encode_v3_responses_semantic_as_anthropic_request(json!({
        "model":"glm-5.3",
        "messages":[{"role":"assistant","tool_calls":[{"id":"call_nested","function":{"name":"functions.mcp__mcpx.exec","arguments":"{\"input\":\"pwd\"}"}}]}],
        "tools":[{"type":"namespace","name":"functions","tools":[{"type":"namespace","name":"mcp__mcpx","tools":[{"type":"custom","name":"exec","format":{"type":"text"}}]}]}]
    })).expect("nested custom history must project");
    assert_eq!(request["tools"][0]["name"], "functions__mcp__mcpx__exec");
    assert_eq!(
        request["messages"][0]["content"][0]["name"],
        "functions__mcp__mcpx__exec"
    );
}

#[test]
fn anthropic_namespace_custom_choice_uses_declared_provider_name() {
    let request = encode_v3_responses_semantic_as_anthropic_request(json!({
        "model":"glm-5.3", "input":"run pwd",
        "tool_choice":{"type":"custom","name":"functions.exec"},
        "tools":[{"type":"namespace","name":"functions","tools":[
            {"type":"custom","name":"exec","format":{"type":"text"}}
        ]}]
    }))
    .expect("namespace custom choice must project to Anthropic");
    assert_eq!(request["tools"][0]["name"], "functions__exec");
    assert_eq!(request["tool_choice"]["name"], "functions__exec");
}

#[test]
fn anthropic_namespace_tool_call_history_uses_declared_provider_name() {
    let request = encode_v3_responses_semantic_as_anthropic_request(json!({
        "model":"glm-5.3",
        "input":[
            {"type":"tool_call","call_id":"call_exec","name":"functions.exec","arguments":"{\"input\":\"pwd\"}"},
            {"type":"tool_call_output","call_id":"call_exec","output":"/tmp"}
        ],
        "tools":[{"type":"namespace","name":"functions","tools":[
            {"type":"custom","name":"exec","format":{"type":"text"}}
        ]}]
    })).expect("tool_call history must project to Anthropic");
    assert_eq!(
        request["messages"][0]["content"][0]["name"],
        "functions__exec"
    );
}

#[test]
fn openai_chat_tool_call_malformed_arguments_project_reversible_anthropic_input() {
    let tool_use = openai_chat_tool_call_as_anthropic_tool_use(&json!({
        "id": "call_malformed_chat",
        "type": "function",
        "function": {
            "name": "exec_command",
            "arguments": "{\"cmd\":\"one\"}{\"cmd\":\"two\"}"
        }
    }))
    .expect("malformed historical Chat arguments project to legal Anthropic input");
    assert_eq!(
        tool_use["input"],
        json!({"input":"{\"cmd\":\"one\"}{\"cmd\":\"two\"}"})
    );
}

#[test]
fn anthropic_tool_use_normalizes_legacy_mcp_function_name() {
    let mut system_parts = Vec::new();
    let messages = chat_messages_as_anthropic_messages(
        &json!([{
            "role": "assistant",
            "tool_calls": [{
                "id": "call_review",
                "type": "function",
                "function": {
                    "name": "functions.mcp__codex_review__review_start",
                    "arguments": "{}"
                }
            }]
        }]),
        &mut system_parts,
    )
    .expect("Anthropic messages must use the provider-safe MCP name");
    assert_eq!(
        messages[0]["content"][0]["name"],
        "functions.mcp__codex_review__review_start"
    );
}

#[test]
fn anthropic_tool_declaration_normalizes_legacy_mcp_function_name() {
    let client_name = "functions.mcp__codex_review__review_start";
    let request = json!({"tools": [{
        "type": "function",
        "function": {"name": client_name, "parameters": {"type": "object"}}
    }]});
    let registry = NamespaceToolIdentityRegistry::from_request(&request, "anthropic").unwrap();
    let (tools, _) = responses_tools_for_anthropic_wire_with_drops(
        request.as_object().unwrap(),
        &registry,
        &mut Vec::new(),
    )
    .expect("Anthropic tools must use the provider-safe MCP name");
    let wire = tools[0]["name"].as_str().unwrap();
    assert_eq!(wire, "functions__mcp__codex_review__review_start");
    assert_eq!(
        registry.flat_function_restore_aliases()[wire].name,
        client_name
    );
}

#[test]
fn responses_tool_history_normalizes_legacy_mcp_function_name() {
    let mut messages = Vec::new();
    responses_input_item_as_anthropic_messages(
        &json!({
            "type": "function_call",
            "call_id": "call_review",
            "name": "functions.mcp__codex_review__review_start",
            "arguments": "{}"
        }),
        &mut messages,
        &mut Vec::new(),
    )
    .expect("Responses tool history must use the provider-safe MCP name");
    assert_eq!(
        messages[0]["content"][0]["name"],
        "functions.mcp__codex_review__review_start"
    );
}

#[test]
fn responses_function_call_malformed_arguments_project_reversible_anthropic_input() {
    let mut object = Map::new();
    object.insert("type".to_string(), json!("function_call"));
    object.insert(
        "arguments".to_string(),
        json!("{\"cmd\":\"one\"}{\"cmd\":\"two\"}"),
    );
    let input = responses_function_call_input(&object)
        .expect("malformed historical Responses arguments project to legal Anthropic input");
    assert_eq!(input, json!({"input":"{\"cmd\":\"one\"}{\"cmd\":\"two\"}"}));
}

#[test]
fn search_named_functions_preserve_declaration_choice_and_paired_history() {
    for name in ["websearch", "web_search", "WebSearch", "WEBSEARCH"] {
        let schema = json!({"type":"object","properties":{"query":{"type":"string"}}});
        for tool in [
            json!({"type":"function","function":{"name":name,"description":"Client search","parameters":schema}}),
            json!({"type":"function","name":name,"description":"Client search","parameters":schema}),
        ] {
            let request = encode_v3_responses_semantic_as_anthropic_request(json!({
                "model":"claude",
                "tools":[tool],
                "tool_choice":{"type":"function","name":name},
                "input":[
                    {"type":"function_call","call_id":"client_search","name":name,"arguments":"{\"query\":\"client query\"}"},
                    {"type":"function_call_output","call_id":"client_search","output":"client result"}
                ]
            })).expect("client functions remain ordinary Anthropic tools");
            assert_eq!(request["tools"][0]["name"], name);
            assert_eq!(request["tools"][0]["description"], "Client search");
            assert_eq!(request["tools"][0]["input_schema"], schema);
            assert!(request["tools"][0].get("type").is_none());
            assert_eq!(request["tool_choice"]["name"], name);
            assert_eq!(request["messages"][0]["content"][0]["type"], "tool_use");
            assert_eq!(request["messages"][0]["content"][0]["name"], name);
            assert_eq!(request["messages"][0]["content"][0]["id"], "client_search");
            assert_eq!(
                request["messages"][0]["content"][0]["input"],
                json!({"query":"client query"})
            );
            assert_eq!(
                request["messages"][1]["content"][0]["tool_use_id"],
                "client_search"
            );
            assert_eq!(
                request["messages"][1]["content"][0]["content"],
                "client result"
            );
        }
    }
}

#[test]
fn native_anthropic_search_declaration_is_preserved_without_synthesis() {
    let tool = json!({
        "type":"web_search_20260209", "name":"web_search",
        "max_uses":2, "allowed_domains":["example.com"],
        "cache_control":{"type":"ephemeral"},
        "user_location":{"type":"approximate","city":"Paris"},
        "opaque":{"nested":[1,2]}
    });
    let mapped = responses_tool_as_anthropic_tool(tool.as_object().unwrap())
        .expect("native declaration must pass through mechanically");
    assert_eq!(mapped, tool);
}

fn bug4beffbf_legal_anthropic_alias(name: &str) -> bool {
    !name.is_empty()
        && name.chars().count() <= 128
        && !name.contains('.')
        && name
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | ':' | ' '))
}

#[test]
fn bug4beffbf_anthropic_dotted_custom_declaration_choice_history_share_alias() {
    let request = encode_v3_responses_semantic_as_anthropic_request(json!({
        "model":"glm-5.3",
        "tools":[{"type":"custom","name":"functions.exec","format":{"type":"text"}}],
        "tool_choice":{"type":"custom","name":"functions.exec"},
        "messages":[
            {"role":"assistant","tool_calls":[{"id":"call_exec","type":"function","function":{"name":"functions.exec","arguments":"{\"input\":\"pwd\"}"}}]},
            {"role":"tool","tool_call_id":"call_exec","content":"/tmp"}
        ]
    }))
    .expect("dotted custom declaration must project to Anthropic");
    let alias = request["tools"][0]["name"].as_str().unwrap();
    assert!(bug4beffbf_legal_anthropic_alias(alias), "alias={alias}");
    assert_eq!(request["tool_choice"]["name"], alias);
    assert_eq!(
        request["messages"][0]["content"][0]["name"], alias,
        "history tool_use must use the same declared alias"
    );
    assert_eq!(
        request["messages"][1]["content"][0]["tool_use_id"],
        "call_exec"
    );

    let context =
        super::super::V3AnthropicResponsesProjectionContext::from_chat_canonical_request(&json!({
            "model":"glm-5.3",
            "tools":[{"type":"custom","name":"functions.exec","format":{"type":"text"}}]
        }))
        .unwrap();
    assert_eq!(
        context.governed_custom_tool_client_name(alias),
        Some("functions.exec")
    );
    assert!(context.namespaced_custom_tool_identity(alias).is_none());
}

#[test]
fn bug4beffbf_anthropic_flat_custom_collision_projects_unique_legal_aliases() {
    let request = encode_v3_responses_semantic_as_anthropic_request(json!({
        "model":"glm-5.3",
        "tools":[
            {"type":"custom","name":"functions.exec","format":{"type":"text"}},
            {"type":"custom","name":"functions__exec","format":{"type":"text"}}
        ],
        "tool_choice":{"type":"custom","name":"functions.exec"},
        "messages":[{"role":"assistant","tool_calls":[{"id":"call_exec","type":"function","function":{"name":"functions.exec","arguments":"{\"input\":\"pwd\"}"}}]}]
    }))
    .expect("colliding flat custom tools must stay distinct on Anthropic");
    let tools = request["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 2);
    let names: Vec<&str> = tools
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    assert!(names
        .iter()
        .all(|name| bug4beffbf_legal_anthropic_alias(name)));
    assert_eq!(
        names
            .iter()
            .collect::<std::collections::BTreeSet<_>>()
            .len(),
        2,
        "colliding identities must receive unique aliases: {names:?}"
    );
    assert!(
        names.contains(&request["tool_choice"]["name"].as_str().unwrap()),
        "tool_choice must reference a declared alias: {request}"
    );
}

#[test]
fn bug4beffbf_anthropic_long_custom_name_is_bounded_to_128_chars() {
    let long_name = format!("{}{}", "a.", "b".repeat(140));
    let request = encode_v3_responses_semantic_as_anthropic_request(json!({
        "model":"glm-5.3",
        "tools":[{"type":"custom","name":long_name,"format":{"type":"text"}}],
        "input":[{"type":"message","role":"user","content":"use tool"}]
    }))
    .expect("overlong dotted custom name must be bounded, not rejected");
    let alias = request["tools"][0]["name"].as_str().unwrap();
    assert!(bug4beffbf_legal_anthropic_alias(alias), "alias={alias}");
    assert_eq!(alias.chars().count(), 128);
}
