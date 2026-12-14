use super::*;
#[cfg(test)]
use serde_json::json;

#[test]
fn chat_finish_rule_mutation_and_conflicts_reach_the_reducer_atomically() {
    use crate::sse_trees::sse_terminal_fsm::V3UpstreamSseTerminalKind as Kind;
    let mut state = V3OpenAiChatSseReducerState::default();
    state
        .apply_chunk(&json!({
            "object":"chat.completion.chunk","id":"initial",
            "choices":[{"index":0,"delta":{"content":"answer"}}]
        }))
        .unwrap();
    let before = state.clone();
    let mut rules = CHAT_FINISH.to_vec();
    rules.push((Some("STOP"), 0, (None, Kind::Failed)));
    let error = state
        .apply_chunk_with_finish_rules(
            &json!({
                "object":"chat.completion.chunk","id":"replaced","new_field":true,
                "choices":[
                    {"index":0,"delta":{},"finish_reason":"length"},
                    {"index":1,"delta":{},"finish_reason":"StOp"}
                ]
            }),
            &rules,
        )
        .unwrap_err();
    assert!(
        matches!(error, V3OpenAiChatSseTreeError::Projection(reason) if reason.contains("ambiguous"))
    );
    assert_eq!(state, before);

    let mut changed = CHAT_FINISH.to_vec();
    changed.iter_mut().find(|row| row.0.is_none()).unwrap().2 = (Some("stop"), Kind::Completed);
    state
        .apply_chunk_with_finish_rules(
            &json!({
                "object":"chat.completion.chunk",
                "choices":[{"index":0,"delta":{},"finish_reason":"Provider.Extra/Case"}]
            }),
            &changed,
        )
        .unwrap();
    assert_eq!(state.phase.terminal_kind(), Some(Kind::Completed));
    assert_eq!(
        state.materialize_completion().unwrap()["choices"][0]["finish_reason"],
        "stop"
    );
}

fn encode_event_json(event: Option<String>, value: &serde_json::Value) -> Vec<u8> {
    crate::sse_object_pipeline::SseObjectFrame::from_event_json(
        event,
        serde_json::to_string(value).unwrap(),
    )
    .unwrap()
    .encode_sse()
    .unwrap()
}

#[test]
fn chat_structured_arguments_survive_json_and_sse_normalization_without_string_repair() {
    for arguments in [
        json!({"q":" exact input \n","nested":{"retain":[1,2]}}),
        json!([]),
        Value::Null,
        json!(true),
        json!(7),
        json!("{\"q\":"),
        json!(""),
        json!("{\"q\":\" x \"}"),
    ] {
        let expected = arguments
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| arguments.to_string());
        let function = json!({"name":"lookup","arguments":arguments});
        let call = json!({"index":0,"id":"call_original","type":"function","function":function});
        let mut reducer = V3OpenAiChatSseReducerState::default();
        reducer
            .apply_chunk(
                &json!({"id":"chatcmpl-structured","object":"chat.completion.chunk","model":"model",
            "choices":[{"index":0,"delta":{"tool_calls":[call]},"finish_reason":"tool_calls"}]}),
            )
            .unwrap();
        let completion = reducer.materialize_completion().unwrap();
        assert_eq!(
            completion["choices"][0]["message"]["tool_calls"][0]["id"],
            "call_original"
        );
        assert_eq!(
            completion["choices"][0]["message"]["tool_calls"][0]["function"]["name"],
            "lookup"
        );
        assert_eq!(
            completion["choices"][0]["message"]["tool_calls"][0]["function"]["arguments"],
            expected
        );
        let typed = parse_v3_openai_chat_json_tool_call(&call).unwrap();
        assert_eq!(typed.function_arguments, Some(expected));
    }
    let call = json!({"id":"call_missing","type":"function","function":{"name":"lookup"}});
    assert_eq!(
        parse_v3_openai_chat_json_tool_call(&call)
            .unwrap()
            .function_arguments,
        None
    );
}

#[test]
fn chat_sse_co_located_refusal_survives_materialization() {
    for delta in [
        json!({"content":"partial text","refusal":"provider declined"}),
        json!({"reasoning_content":"partial reasoning","refusal":"provider declined"}),
        json!({"role":"assistant","content":" partial text ","reasoning_content":" partial reasoning ","refusal":" provider declined "}),
        json!({"tool_calls":[{"index":0,"id":"call_opaque","type":"function","function":{"name":"lookup","arguments":"not JSON {"}}],"refusal":"provider declined"}),
        json!({"content":"partial text","reasoning_content":"partial reasoning","tool_calls":[{"index":0,"id":"call_opaque","type":"function","function":{"name":"lookup","arguments":"not JSON {"}}],"refusal":"provider declined"}),
    ] {
        let mut reducer = V3OpenAiChatSseReducerState::default();
        reducer.apply_chunk(&json!({"id":"chat_refusal","object":"chat.completion.chunk","model":"wire-test","choices":[{"index":0,"delta":delta,"finish_reason":null}]})).unwrap();
        reducer.apply_chunk(&json!({"id":"chat_refusal","object":"chat.completion.chunk","model":"wire-test","choices":[{"index":0,"delta":{},"finish_reason":"content_filter"}]})).unwrap();
        let completion = reducer.materialize_completion().unwrap();
        let message = &completion["choices"][0]["message"];
        assert_eq!(message["refusal"], delta["refusal"], "{delta}");
        assert_eq!(completion["choices"][0]["finish_reason"], "content_filter");
        if let Some(text) = delta.get("content") {
            assert_eq!(&message["content"], text);
        }
        if let Some(reasoning) = delta.get("reasoning_content") {
            assert_eq!(&message["reasoning_content"], reasoning);
        }
        if let Some(role) = delta.get("role") {
            assert_eq!(&message["role"], role);
        }
        if delta.get("tool_calls").is_some() {
            assert_eq!(message["tool_calls"][0]["id"], "call_opaque");
            assert_eq!(message["tool_calls"][0]["function"]["name"], "lookup");
            assert_eq!(
                message["tool_calls"][0]["function"]["arguments"],
                "not JSON {"
            );
        }
    }
}

struct RewriteChatHook {
    notified: bool,
}

impl V3OpenAiChatSseSemanticHook for RewriteChatHook {
    fn notify(&mut self, input: &V3OpenAiChatSseHookInput<'_>) -> Result<(), String> {
        self.notified = input.protocol.object == "chat.completion.chunk";
        Ok(())
    }

    fn rewrite(
        &mut self,
        semantic: &mut V3OpenAiChatSseSemanticObject,
    ) -> Result<(), V3OpenAiChatSseTreeError> {
        rewrite_v3_openai_chat_sse_content(
            &mut semantic.choices[0],
            V3OpenAiChatSseContentRewrite::Text("hooked".to_owned()),
        )
    }
}

#[test]
fn chat_sse_keeps_text_and_tool_call_semantics_distinct() {
    let semantic = classify_v3_openai_chat_sse_chunk(&json!({
        "object":"chat.completion.chunk",
        "choices":[
            {"index":0,"delta":{"content":"hello"},"finish_reason":null},
            {"index":1,"delta":{"tool_calls":[{"index":0,"id":"call_1","function":{"name":"lookup","arguments":"{}"}}]},"finish_reason":null}
        ]
    })).unwrap();
    assert!(matches!(
        semantic.choices[0].delta,
        V3OpenAiChatSseDelta::Text(_)
    ));
    assert!(matches!(
        semantic.choices[1].delta,
        V3OpenAiChatSseDelta::ToolCalls(_)
    ));
}

#[test]
fn chat_sse_preserves_reasoning_on_tool_call_delta() {
    let input = json!({
        "object": "chat.completion.chunk",
        "choices": [
            {
                "index": 0,
                "delta": {
                    "reasoning_content": "调用工具 rcc_probe：用户明确要求执行探测",
                    "tool_calls": [
                        {
                            "index": 0,
                            "id": "call_1",
                            "function": {
                                "name": "rcc_probe",
                                "arguments": "{\"value\":\"x\"}"
                            }
                        }
                    ]
                },
                "finish_reason": null
            }
        ]
    });

    let semantic = classify_v3_openai_chat_sse_chunk(&input).unwrap();
    let projected = project_v3_openai_chat_sse_chunk_json(&semantic);
    assert_eq!(
        projected["choices"][0]["delta"]["reasoning_content"],
        "调用工具 rcc_probe：用户明确要求执行探测"
    );
    assert_eq!(
        projected["choices"][0]["delta"]["tool_calls"][0]["function"]["arguments"],
        "{\"value\":\"x\"}"
    );
}

#[test]
fn chat_sse_null_usage_is_absent_but_scalar_usage_is_rejected() {
    let semantic = classify_v3_openai_chat_sse_chunk(&json!({
        "object":"chat.completion.chunk",
        "choices":[],
        "usage":null
    }))
    .unwrap();
    assert!(semantic.usage.is_none());

    assert!(matches!(
        classify_v3_openai_chat_sse_chunk(&json!({
            "object":"chat.completion.chunk",
            "choices":[],
            "usage":"not-an-object"
        })),
        Err(V3OpenAiChatSseTreeError::UsageNotObject)
    ));
}

#[test]
fn chat_sse_rewrite_preserves_choice_index_and_finish_reason() {
    let mut choice = classify_v3_openai_chat_sse_chunk(&json!({
        "object":"chat.completion.chunk",
        "choices":[{"index":3,"delta":{"content":"old"},"finish_reason":"stop"}]
    }))
    .unwrap()
    .choices
    .remove(0);
    rewrite_v3_openai_chat_sse_content(
        &mut choice,
        V3OpenAiChatSseContentRewrite::Text("new".to_owned()),
    )
    .unwrap();
    assert_eq!(choice.index, 3);
    assert_eq!(choice.finish_reason.as_deref(), Some("stop"));
    assert!(matches!(choice.delta, V3OpenAiChatSseDelta::Text(ref value) if value == "new"));
}

#[test]
fn chat_choice_round_trip_rebuilds_from_normalized_tree() {
    let input = json!({
        "index":3,
        "delta":{"content":"old","provider_extension":{"keep":true}},
        "finish_reason":"stop"
    });
    let mut choice = classify_v3_openai_chat_sse_chunk(&json!({
        "object":"chat.completion.chunk",
        "choices":[input.clone()]
    }))
    .unwrap()
    .choices
    .remove(0);
    rewrite_v3_openai_chat_sse_content(
        &mut choice,
        V3OpenAiChatSseContentRewrite::Text("new".to_owned()),
    )
    .unwrap();
    let output = choice.to_normalized_value();
    assert_eq!(output["index"], 3);
    assert_eq!(output["finish_reason"], "stop");
    assert_eq!(output["delta"]["content"], "new");
    assert_eq!(output["delta"]["provider_extension"]["keep"], true);
}

#[test]
fn chat_normalized_choice_projects_to_json_and_sse() {
    let input = json!({
        "index":3,
        "delta":{"content":"hello","provider_extension":{"keep":true}},
        "finish_reason":null
    });
    let choice = classify_v3_openai_chat_sse_chunk(&json!({
        "object":"chat.completion.chunk",
        "choices":[input.clone()]
    }))
    .unwrap()
    .choices
    .into_iter()
    .next()
    .unwrap();
    assert_eq!(choice.to_normalized_value(), input);
    let bytes = encode_event_json(
        Some("chat.completion.chunk".to_owned()),
        &choice.to_normalized_value(),
    );
    let mut decoder = routecodex_v3_sse::SseIncrementalDecoder::new(
        routecodex_v3_sse::SseTransportLimits::default(),
    );
    let frame = decoder
        .push(routecodex_v3_sse::build_v3_sse_transport_in_01_raw_chunk(
            &bytes,
        ))
        .unwrap()
        .pop()
        .unwrap();
    let object = crate::sse_object_pipeline::SseObjectFrame::from_frame(&frame);
    assert_eq!(object.event_name(), Some("chat.completion.chunk"));
    assert_eq!(object.data_value(), Some(&input));
}

#[test]
fn chat_semantic_chunk_projection_preserves_envelope_and_choice_extensions() {
    let input = json!({
        "id":"chatcmpl_1",
        "object":"chat.completion.chunk",
        "created":1,
        "model":"model-a",
        "provider_extension":{"keep":true},
        "choices":[{
            "index":0,
            "delta":{"content":"before","provider_extension":{"choice":true}},
            "finish_reason":null
        }]
    });
    let semantic = classify_v3_openai_chat_sse_chunk(&input).unwrap();
    assert_eq!(project_v3_openai_chat_sse_chunk_json(&semantic), input);
    let bytes = encode_event_json(
        Some("chat.completion.chunk".to_owned()),
        &semantic.to_normalized_value(),
    );
    let mut decoder = routecodex_v3_sse::SseIncrementalDecoder::new(
        routecodex_v3_sse::SseTransportLimits::default(),
    );
    let frame = decoder
        .push(routecodex_v3_sse::build_v3_sse_transport_in_01_raw_chunk(
            &bytes,
        ))
        .unwrap()
        .pop()
        .unwrap();
    let object = crate::sse_object_pipeline::SseObjectFrame::from_frame(&frame);
    assert_eq!(object.data_value(), Some(&input));
}

#[test]
fn chat_semantic_hook_notifies_and_rewrites_typed_choice() {
    let input = json!({
        "object":"chat.completion.chunk",
        "choices":[{"index":0,"delta":{"content":"before"},"finish_reason":null}]
    });
    let mut semantic = classify_v3_openai_chat_sse_chunk(&input).unwrap();
    let transport = V3OpenAiChatSseTransportObject::new(None, input.clone());
    let protocol = V3OpenAiChatSseProtocolMetadata::from_chunk(&input).unwrap();
    let mut hook = RewriteChatHook { notified: false };
    apply_v3_openai_chat_sse_semantic_hook_with_observation(
        &mut semantic,
        &transport,
        &protocol,
        &mut hook,
        None,
    )
    .unwrap();
    assert!(hook.notified);
    assert_eq!(
        semantic.to_normalized_value()["choices"][0]["delta"]["content"],
        "hooked"
    );
}

#[test]
fn chat_reasoning_usage_and_terminal_are_typed_reducer_fields() {
    let mut reducer = V3OpenAiChatSseReducerState::default();
    reducer
        .apply_chunk(&json!({
            "id":"chat_1",
            "object":"chat.completion.chunk",
            "created":1,
            "model":"model-a",
            "choices":[{"index":0,"delta":{"reasoning_content":"plan"},"finish_reason":null}],
            "usage":{"prompt_tokens":2,"completion_tokens":3,"total_tokens":5,"provider_extension":{"keep":true}}
        }))
        .unwrap();
    reducer
        .apply_chunk(&json!({
            "object":"chat.completion.chunk",
            "choices":[{"index":0,"delta":{},"finish_reason":"stop"}]
        }))
        .unwrap();
    assert!(matches!(
        reducer.choices[0].delta,
        V3OpenAiChatSseDelta::Reasoning(ref value) if value == "plan"
    ));
    assert_eq!(reducer.usage.as_ref().unwrap().total_tokens, Some(5));
    assert_eq!(
        reducer.usage.as_ref().unwrap().extensions[0].name,
        "provider_extension"
    );
    assert_eq!(
        reducer.phase.terminal_kind(),
        Some(crate::sse_trees::sse_terminal_fsm::V3UpstreamSseTerminalKind::Completed)
    );
}

#[test]
fn chat_reducer_materializes_one_typed_completion_from_delta_tree() {
    let mut reducer = V3OpenAiChatSseReducerState::default();
    reducer
        .apply_chunk(&json!({
            "id":"chatcmpl_typed_1",
            "object":"chat.completion.chunk",
            "created":7,
            "model":"chat-model",
            "choices":[{"index":0,"delta":{"role":"assistant","content":"hello "},"finish_reason":null}]
        }))
        .unwrap();
    reducer
        .apply_chunk(&json!({
            "id":"chatcmpl_typed_1",
            "object":"chat.completion.chunk",
            "created":7,
            "model":"chat-model",
            "choices":[{"index":0,"delta":{"content":"world"},"finish_reason":null}]
        }))
        .unwrap();
    reducer
        .apply_chunk(&json!({
            "id":"chatcmpl_typed_1",
            "object":"chat.completion.chunk",
            "choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"id":"call_1","function":{"name":"lookup","arguments":"{\"q\":"}}]},"finish_reason":null}]
        }))
        .unwrap();
    reducer
        .apply_chunk(&json!({
            "id":"chatcmpl_typed_1",
            "object":"chat.completion.chunk",
            "choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"function":{"arguments":"\"x\"}"}}]},"finish_reason":"tool_calls"}],
            "usage":{"prompt_tokens":1,"completion_tokens":2,"total_tokens":3}
        }))
        .unwrap();

    let output = reducer.materialize_completion().unwrap();
    assert_eq!(output["id"], "chatcmpl_typed_1");
    assert_eq!(output["choices"][0]["message"]["content"], "hello world");
    assert_eq!(
        output["choices"][0]["message"]["tool_calls"][0]["function"]["arguments"],
        "{\"q\":\"x\"}"
    );
    assert_eq!(output["choices"][0]["finish_reason"], "tool_calls");
    assert_eq!(output["usage"]["total_tokens"], 3);
}

#[test]
fn chat_reducer_preserves_tool_name_when_provider_repeats_empty_name_delta() {
    let mut reducer = V3OpenAiChatSseReducerState::default();
    reducer
        .apply_chunk(&json!({
            "id":"chatcmpl_empty_name_delta",
            "object":"chat.completion.chunk",
            "choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"id":"call_1","function":{"name":"exec_command","arguments":""}}]},"finish_reason":null}]
        }))
        .unwrap();
    reducer
        .apply_chunk(&json!({
            "id":"chatcmpl_empty_name_delta",
            "object":"chat.completion.chunk",
            "choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"function":{"name":"","arguments":"{\"cmd\":\"pwd\"}"}}]},"finish_reason":"tool_calls"}]
        }))
        .unwrap();

    let output = reducer.materialize_completion().unwrap();
    assert_eq!(
        output["choices"][0]["message"]["tool_calls"][0]["function"]["name"],
        "exec_command"
    );
}

#[test]
fn chat_reducer_still_rejects_tool_call_that_never_has_a_name() {
    let mut reducer = V3OpenAiChatSseReducerState::default();
    reducer
        .apply_chunk(&json!({
            "id":"chatcmpl_missing_name",
            "object":"chat.completion.chunk",
            "choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"id":"call_1","function":{"name":"","arguments":"{}"}}]},"finish_reason":"tool_calls"}]
        }))
        .unwrap();

    let error = reducer.materialize_completion().unwrap_err();
    assert!(error.to_string().contains("missing function name"));
}

#[test]
fn chat_reducer_keeps_every_tool_call_emitted_in_one_delta() {
    let mut reducer = V3OpenAiChatSseReducerState::default();
    reducer
        .apply_chunk(&json!({
            "id":"chatcmpl_two_calls",
            "object":"chat.completion.chunk",
            "choices":[{"index":0,"delta":{"tool_calls":[
                {"index":0,"id":"call_1","function":{"name":"lookup","arguments":"{}"}},
                {"index":1,"id":"call_2","function":{"name":"exec_command","arguments":"{\"cmd\":\"pwd\"}"}}
            ]},"finish_reason":"tool_calls"}]
        }))
        .unwrap();

    let output = reducer.materialize_completion().unwrap();
    let calls = output["choices"][0]["message"]["tool_calls"]
        .as_array()
        .unwrap();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0]["id"], "call_1");
    assert_eq!(calls[1]["id"], "call_2");
    assert_eq!(calls[1]["function"]["name"], "exec_command");
}

#[test]
fn chat_reducer_keeps_late_tool_call_id_from_next_delta_after_multi_call_delta() {
    let mut reducer = V3OpenAiChatSseReducerState::default();
    reducer
        .apply_chunk(&json!({
            "id":"chatcmpl_late_tool_call_id",
            "object":"chat.completion.chunk",
            "choices":[{"index":0,"delta":{"tool_calls":[
                {"index":0,"function":{"name":"lookup","arguments":"{}"}},
                {"index":1,"id":"call_2","function":{"name":"exec_command","arguments":"{\"cmd\":\"pwd\"}"}}
            ]},"finish_reason":null}]
        }))
        .unwrap();
    reducer
        .apply_chunk(&json!({
            "id":"chatcmpl_late_tool_call_id",
            "object":"chat.completion.chunk",
            "choices":[{"index":0,"delta":{"tool_calls":[
                {"index":0,"id":"call_1","function":{"name":"lookup","arguments":"{}"}}
            ]},"finish_reason":"tool_calls"}]
        }))
        .unwrap();

    let output = reducer.materialize_completion().unwrap();
    let calls = output["choices"][0]["message"]["tool_calls"]
        .as_array()
        .unwrap();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0]["id"], "call_1");
    assert_eq!(calls[1]["id"], "call_2");
}

#[test]
fn chat_reducer_splits_reused_wire_index_when_tool_call_id_changes() {
    let mut reducer = V3OpenAiChatSseReducerState::default();
    reducer
        .apply_chunk(&json!({
            "id":"chatcmpl_reused_index",
            "object":"chat.completion.chunk",
            "choices":[{"index":0,"delta":{"tool_calls":[
                {"index":0,"id":"call_first","type":"function","function":{"name":"exec_command","arguments":"{\"cmd\":\"fir"}}
            ]},"finish_reason":null}]
        }))
        .unwrap();
    reducer
        .apply_chunk(&json!({
            "id":"chatcmpl_reused_index",
            "object":"chat.completion.chunk",
            "choices":[{"index":0,"delta":{"tool_calls":[
                {"index":0,"id":"call_second","type":"function","function":{"name":"exec_command","arguments":"{\"cmd\":\"second\"}"}}
            ]},"finish_reason":null}]
        }))
        .unwrap();
    reducer
        .apply_chunk(&json!({
            "id":"chatcmpl_reused_index",
            "object":"chat.completion.chunk",
            "choices":[{"index":0,"delta":{"tool_calls":[
                {"index":0,"id":"call_first","function":{"arguments":"st\"}"}}
            ]},"finish_reason":null}]
        }))
        .unwrap();
    reducer
        .apply_chunk(&json!({
            "id":"chatcmpl_reused_index",
            "object":"chat.completion.chunk",
            "choices":[{"index":0,"delta":{"tool_calls":[
                {"index":1,"id":"call_third","type":"function","function":{"name":"exec_command","arguments":"{\"cmd\":\"third\"}"}}
            ]},"finish_reason":null}]
        }))
        .unwrap();
    reducer
        .apply_chunk(&json!({
            "id":"chatcmpl_reused_index",
            "object":"chat.completion.chunk",
            "choices":[{"index":0,"delta":{},"finish_reason":"tool_calls"}]
        }))
        .unwrap();

    let output = reducer.materialize_completion().unwrap();
    let calls = output["choices"][0]["message"]["tool_calls"]
        .as_array()
        .unwrap();
    assert_eq!(calls.len(), 3);
    assert_eq!(calls[0]["id"], "call_first");
    assert_eq!(calls[1]["id"], "call_second");
    assert_eq!(calls[2]["id"], "call_third");
    for (call, expected) in calls.iter().zip(["first", "second", "third"]) {
        let arguments = call["function"]["arguments"].as_str().unwrap();
        let parsed: Value = serde_json::from_str(arguments).unwrap();
        assert_eq!(parsed["cmd"], expected);
    }
}

#[test]
fn chat_reducer_keeps_same_id_continuation_and_parallel_index_separate() {
    let mut reducer = V3OpenAiChatSseReducerState::default();
    reducer
        .apply_chunk(&json!({
            "id":"chatcmpl_same_id",
            "object":"chat.completion.chunk",
            "choices":[{"index":0,"delta":{"tool_calls":[
                {"index":0,"id":"call_same","type":"function","function":{"name":"exec_command","arguments":"{\"cmd\":\"sa"}}
            ]},"finish_reason":null}]
        }))
        .unwrap();
    reducer
        .apply_chunk(&json!({
            "id":"chatcmpl_same_id",
            "object":"chat.completion.chunk",
            "choices":[{"index":0,"delta":{"tool_calls":[
                {"index":1,"id":"call_parallel","type":"function","function":{"name":"exec_command","arguments":"{\"cmd\":\"pa"}}
            ]},"finish_reason":null}]
        }))
        .unwrap();
    reducer
        .apply_chunk(&json!({
            "id":"chatcmpl_same_id",
            "object":"chat.completion.chunk",
            "choices":[{"index":0,"delta":{"tool_calls":[
                {"index":0,"id":"call_same","function":{"arguments":"me\"}"}}
            ]},"finish_reason":null}]
        }))
        .unwrap();
    reducer
        .apply_chunk(&json!({
            "id":"chatcmpl_same_id",
            "object":"chat.completion.chunk",
            "choices":[{"index":0,"delta":{"tool_calls":[
                {"index":1,"function":{"arguments":"rallel\"}"}}
            ]},"finish_reason":null}]
        }))
        .unwrap();
    reducer
        .apply_chunk(&json!({
            "id":"chatcmpl_same_id",
            "object":"chat.completion.chunk",
            "choices":[{"index":0,"delta":{},"finish_reason":"tool_calls"}]
        }))
        .unwrap();

    let output = reducer.materialize_completion().unwrap();
    let calls = output["choices"][0]["message"]["tool_calls"]
        .as_array()
        .unwrap();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0]["id"], "call_same");
    assert_eq!(calls[0]["function"]["arguments"], "{\"cmd\":\"same\"}");
    assert_eq!(calls[1]["id"], "call_parallel");
    assert_eq!(calls[1]["function"]["arguments"], "{\"cmd\":\"parallel\"}");
}

#[test]
fn chat_reducer_preserves_cross_index_duplicate_ids_for_resp03_validation() {
    let mut reducer = V3OpenAiChatSseReducerState::default();
    reducer
        .apply_chunk(&json!({
            "id":"chatcmpl_duplicate_id",
            "object":"chat.completion.chunk",
            "choices":[{"index":0,"delta":{"tool_calls":[
                {"index":0,"id":"call_duplicate","type":"function","function":{"name":"exec_command","arguments":"{\"cmd\":\"first\"}"}}
            ]},"finish_reason":null}]
        }))
        .unwrap();
    reducer
        .apply_chunk(&json!({
            "id":"chatcmpl_duplicate_id",
            "object":"chat.completion.chunk",
            "choices":[{"index":0,"delta":{"tool_calls":[
                {"index":1,"id":"call_duplicate","type":"function","function":{"name":"exec_command","arguments":"{\"cmd\":\"second\"}"}}
            ]},"finish_reason":null}]
        }))
        .unwrap();
    reducer
        .apply_chunk(&json!({
            "id":"chatcmpl_duplicate_id",
            "object":"chat.completion.chunk",
            "choices":[{"index":0,"delta":{},"finish_reason":"tool_calls"}]
        }))
        .unwrap();

    let output = reducer.materialize_completion().unwrap();
    let calls = output["choices"][0]["message"]["tool_calls"]
        .as_array()
        .unwrap();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0]["id"], "call_duplicate");
    assert_eq!(calls[0]["function"]["arguments"], "{\"cmd\":\"first\"}");
    assert_eq!(calls[1]["id"], "call_duplicate");
    assert_eq!(calls[1]["function"]["arguments"], "{\"cmd\":\"second\"}");
}

#[test]
fn chat_reducer_keeps_tool_call_when_terminal_delta_also_has_empty_content() {
    let mut reducer = V3OpenAiChatSseReducerState::default();
    reducer
        .apply_chunk(&json!({
            "id":"chatcmpl_empty_content_tool_call",
            "object":"chat.completion.chunk",
            "choices":[{"index":0,"delta":{"role":"assistant","content":""},"finish_reason":null}]
        }))
        .unwrap();
    reducer
        .apply_chunk(&json!({
            "id":"chatcmpl_empty_content_tool_call",
            "object":"chat.completion.chunk",
            "choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"id":"call_exec_command","type":"function","function":{"name":"exec_command","arguments":"{\"cmd\":\"pwd\"}"}}],"content":""},"finish_reason":"tool_calls"}]
        }))
        .unwrap();

    let output = reducer.materialize_completion().unwrap();
    assert_eq!(
        output["choices"][0]["message"]["tool_calls"][0]["function"]["arguments"],
        "{\"cmd\":\"pwd\"}"
    );
    assert_eq!(output["choices"][0]["finish_reason"], "tool_calls");
}

#[test]
fn chat_reducer_preserves_unknown_finish_reason() {
    let mut reducer = V3OpenAiChatSseReducerState::default();
    reducer
        .apply_chunk(&json!({
            "object":"chat.completion.chunk",
            "choices":[{"index":0,"delta":{},"finish_reason":"future_reason"}]
        }))
        .unwrap();
    assert_eq!(
        reducer.phase.terminal_kind(),
        Some(crate::sse_trees::sse_terminal_fsm::V3UpstreamSseTerminalKind::Opaque)
    );
    assert_eq!(
        reducer.materialize_completion().unwrap()["choices"][0]["finish_reason"],
        "future_reason"
    );
}

#[test]
fn chat_reducer_materializes_length_and_max_token_aliases_as_length() {
    for finish_reason in [
        "length",
        "max_tokens",
        "max_output_tokens",
        "max-tokens",
        "max-output-tokens",
    ] {
        let mut reducer = V3OpenAiChatSseReducerState::default();
        reducer
            .apply_chunk(&json!({
                "object":"chat.completion.chunk",
                "choices":[{"index":0,"delta":{"content":"partial"},"finish_reason":finish_reason}]
            }))
            .unwrap();

        assert!(matches!(
            reducer.phase.terminal_kind(),
            Some(crate::sse_trees::sse_terminal_fsm::V3UpstreamSseTerminalKind::Length)
        ));
        assert_eq!(
            reducer.materialize_completion().unwrap()["choices"][0]["finish_reason"],
            "length"
        );
    }
}

#[test]
fn chat_reducer_treats_empty_sse_finish_reason_as_nonterminal() {
    let mut reducer = V3OpenAiChatSseReducerState::default();
    reducer
        .apply_chunk(&json!({
            "object":"chat.completion.chunk",
            "choices":[{"index":0,"delta":{"content":"hello"},"finish_reason":""}]
        }))
        .unwrap();
    assert!(!reducer.phase.is_terminal());
    assert_eq!(
        reducer.choices[0].to_normalized_value()["finish_reason"],
        ""
    );
    reducer
        .apply_chunk(&json!({
            "object":"chat.completion.chunk",
            "choices":[{"index":0,"delta":{},"finish_reason":"stop"}]
        }))
        .unwrap();
    assert_eq!(
        reducer.materialize_completion().unwrap()["choices"][0]["finish_reason"],
        "stop"
    );
}

#[test]
fn chat_reducer_treats_blank_sse_finish_reason_as_nonterminal() {
    let mut reducer = V3OpenAiChatSseReducerState::default();
    reducer
        .apply_chunk(&json!({
            "object":"chat.completion.chunk",
            "choices":[{"index":0,"delta":{"content":"hello"},"finish_reason":"  "}]
        }))
        .unwrap();
    assert!(!reducer.phase.is_terminal());
    reducer
        .apply_chunk(&json!({
            "object":"chat.completion.chunk",
            "choices":[{"index":0,"delta":{},"finish_reason":"stop"}]
        }))
        .unwrap();
    assert_eq!(
        reducer.materialize_completion().unwrap()["choices"][0]["finish_reason"],
        "stop"
    );
}

#[test]
fn chat_json_document_round_trips_choices_messages_tools_usage_and_extensions() {
    let input = json!({
        "id": "chatcmpl_json_1",
        "object": "chat.completion",
        "created": 7,
        "model": "chat-model",
        "system_fingerprint": "fp_1",
        "choices": [{
            "index": 0,
            "message": {
                "role": "assistant",
                "content": "hello",
                "refusal": null,
                "tool_calls": [{
                    "id": "call_1",
                    "type": "function",
                    "function": {"name": "lookup", "arguments": "{\"q\":\"x\"}"}
                }],
                "reasoning_content": "typed reasoning extension"
            },
            "finish_reason": "tool_calls",
            "choice_extension": true
        }],
        "usage": {"prompt_tokens": 1, "completion_tokens": 2, "total_tokens": 3},
        "document_extension": {"keep": true}
    });

    let document = V3OpenAiChatJsonDocument::from_json(&input).unwrap();
    assert_eq!(document.choices.len(), 1);
    assert_eq!(document.choices[0].index, 0);
    assert_eq!(document.choices[0].message.tool_calls.len(), 1);
    assert_eq!(
        document.choices[0].message.tool_calls[0]
            .function_name
            .as_deref(),
        Some("lookup")
    );
    assert_eq!(document.to_normalized_value(), input);
    assert_eq!(
        V3OpenAiChatJsonDocument::from_json(&document.to_normalized_value()).unwrap(),
        document
    );
}

#[test]
fn chat_json_document_rejects_stream_chunk_and_malformed_choice() {
    assert!(matches!(
        V3OpenAiChatJsonDocument::from_json(&json!({
            "object": "chat.completion.chunk",
            "choices": []
        })),
        Err(V3OpenAiChatJsonTreeError::WrongObjectType)
    ));
    assert!(matches!(
        V3OpenAiChatJsonDocument::from_json(&json!({
            "object": "chat.completion",
            "choices": [{"index": 0, "message": {"content": 3}}]
        })),
        Err(V3OpenAiChatJsonTreeError::ContentShapeInvalid)
    ));
}
