use super::*;

#[test]
fn resp03_relay_tool_kind_precedence_preserves_calls_and_arguments() {
    use V3HubRelayToolKind::{ApplyPatch, Custom, Function, Mcp, Native};
    let output = json!([
        {"type":"custom_tool_call","name":"apply_patch","call_id":"patch","input":"not a patch"},
        {"type":"custom_tool_call","name":"mcp__example","call_id":"custom","input":"raw"},
        {"type":"function_call","name":"mcp.lookup","call_id":"m1","arguments":"{}"},
        {"type":"function_call","name":"mcp__lookup","call_id":"m2","arguments":"{}"},
        {"type":"function_call","name":"native.lookup","call_id":"n1","arguments":"{}"},
        {"type":"function_call","name":"native__lookup","call_id":"n2","arguments":"{}"},
        {"type":"function_call","name":"ordinary","call_id":"plain","arguments":"{bad"}
    ]);
    let raw = build_v3_provider_resp_inbound_01_raw(
        json!({"id":"resp_kind","status":"completed","output":output}),
        V3HubEntryProtocol::Responses,
        V3HubProviderWireProtocol::Responses,
        V3HubExecutionMode::Relay,
        V3HubInvocationSource::Client,
        V3HubTransportIntent::Json,
    );
    let compat = build_provider_resp_compat_02_from_v3_provider_resp_inbound_01(raw).unwrap();
    let inbound = build_v3_hub_resp_inbound_02_from_provider_resp_compat_02(compat).unwrap();
    let governed = govern_v3_hub_relay_response(inbound, &V3HubRelayResponseHookProfile::empty())
        .unwrap()
        .into_governed();
    assert_eq!(
        governed.tool_call_kinds(),
        [ApplyPatch, Custom, Mcp, Mcp, Native, Native, Function]
    );
    assert_eq!(governed.finalized_payload()["output"], output);
}

#[test]
fn resp03_candidate_association_think_removal_and_split() {
    let mut payload = json!({
        "output":[
            {"type":"output_text","text":""},
            {"type":"output_text","text":"<think>one</think>visible"},
            {"type":"output_text","text":"<think>two</think>"},
            {"type":"function_call","name":"evaluate","call_id":"call","arguments":"{}"}
        ],
        "gemini_candidate_outcomes":[
            {"candidate_index":7,"finishReason":"STOP","output_indices":[0,2]},
            {"candidate_index":3,"finishReason":"STOP","output_indices":[1,3]}
        ]
    });
    assert!(harvest_v3_responses_think_blocks(&mut payload));
    assert_eq!(payload["output"].as_array().unwrap().len(), 4);
    assert_eq!(
        payload["gemini_candidate_outcomes"][0]["output_indices"],
        json!([2])
    );
    assert_eq!(
        payload["gemini_candidate_outcomes"][1]["output_indices"],
        json!([0, 1, 3])
    );
    assert_eq!(payload["output"][2]["summary"][0]["text"], "two");
    assert_eq!(payload["output"][3]["call_id"], "call");
    let once = payload.clone();
    assert!(!harvest_v3_responses_think_blocks(&mut payload));
    assert_eq!(payload, once);
}

#[test]
fn resp03_native_apply_patch_input_that_looks_like_json_is_preserved() {
    let native_inputs = [
        r#"{"input":"*** Begin Patch\\n*** End Patch","other":"\\u4e2d"}"#,
        "*** Begin Patch\r\n*** Update File: /tmp/含 空格.txt\r\n@@\r\n-old\r\n+new\r\n*** End Patch",
        "*** Begin Patch\n*** Add File: relative.txt\n+no terminal newline\n*** End Patch",
        "",
    ];
    for native_input in native_inputs {
        let mut item = json!({
            "type": "custom_tool_call",
            "call_id": "call_native_json",
            "name": "apply_patch",
            "input": native_input
        });
        let before = item.clone();

        let changed = project_v3_apply_patch_freeform_output_item_at_resp03(
            item.as_object_mut().expect("tool item object"),
        );

        assert!(!changed, "native freeform input must not be unwrapped");
        assert_eq!(item, before, "native input bytes must reach the client");
    }
}

#[test]
fn resp03_harvests_responses_think_block_into_reasoning_summary() {
    let mut payload = json!({
        "id": "resp_think_visible",
        "status": "completed",
        "output": [{"type":"output_text","text":"<think>Need inspect state.</think>Visible answer"}],
        "output_text": "<think>Need inspect state.</think>Visible answer"
    });

    assert!(harvest_v3_responses_think_blocks(&mut payload));
    assert_eq!(payload["output"][0]["type"], "reasoning");
    assert_eq!(
        payload["output"][0]["summary"][0]["text"],
        "Need inspect state."
    );
    assert_eq!(payload["output"][1]["type"], "output_text");
    assert_eq!(payload["output"][1]["text"], "Visible answer");
    assert_eq!(payload["output_text"], "Visible answer");
    assert!(!payload.to_string().contains("<think>"));
    assert!(!payload.to_string().contains("</think>"));
}

#[test]
fn resp03_drops_think_only_visible_text_after_reasoning_mapping() {
    let mut payload = json!({
        "id": "resp_think_only",
        "status": "completed",
        "output": [{"type":"output_text","text":"<think>private plan</think>"}],
        "output_text": "<think>private plan</think>"
    });

    assert!(harvest_v3_responses_think_blocks(&mut payload));
    assert_eq!(payload["output"].as_array().expect("output").len(), 1);
    assert_eq!(payload["output"][0]["type"], "reasoning");
    assert_eq!(payload["output"][0]["summary"][0]["text"], "private plan");
    assert!(payload.get("output_text").is_none());
}

#[test]
fn resp03_openai_chat_think_block_becomes_reasoning_content() {
    let mut payload = json!({
        "choices": [{
            "message": {
                "role": "assistant",
                "content": "A<think>hidden chain</think>B"
            },
            "finish_reason": "stop"
        }]
    });

    assert!(harvest_v3_openai_chat_think_blocks(&mut payload));
    let message = &payload["choices"][0]["message"];
    assert_eq!(message["content"], "AB");
    assert_eq!(message["reasoning_content"], "hidden chain");
    assert!(!payload.to_string().contains("<think>"));
}

#[test]
fn resp03_think_harvest_preserves_visible_text_bytes_outside_tags() {
    let harvest = harvest_v3_think_text("  before\n<think>private</think> after  ");

    assert!(harvest.changed);
    assert_eq!(harvest.visible_text, "  before\n after  ");
    assert_eq!(harvest.reasoning_segments, vec!["private".to_string()]);
}

#[test]
fn resp03_think_harvest_removes_orphan_open_tag_and_keeps_content() {
    let harvest = harvest_v3_think_text("before <think>visible continuation");
    assert!(harvest.changed);
    assert_eq!(harvest.visible_text, "before visible continuation");
    assert!(harvest.reasoning_segments.is_empty());
}

#[test]
fn resp03_think_harvest_removes_orphan_close_tag() {
    let harvest = harvest_v3_think_text("before </think> after");
    assert!(harvest.changed);
    assert_eq!(harvest.visible_text, "before  after");
    assert!(harvest.reasoning_segments.is_empty());
}

#[test]
fn resp03_think_harvest_collects_multiple_paired_blocks_in_order() {
    let harvest = harvest_v3_think_text("A<think> first </think>B<think>second</think>C");
    assert_eq!(harvest.visible_text, "ABC");
    assert_eq!(
        harvest.reasoning_segments,
        vec!["first".to_string(), "second".to_string()]
    );
}

#[test]
fn resp03_think_harvest_removes_orphan_close_before_paired_block() {
    let harvest = harvest_v3_think_text("A</think>B<think>private</think>C");
    assert_eq!(harvest.visible_text, "ABC");
    assert_eq!(harvest.reasoning_segments, vec!["private".to_string()]);
}

#[test]
fn resp03_strips_encrypted_content_from_reasoning_entries_but_keeps_plaintext() {
    let mut payload = json!({
        "id": "resp_enc",
        "status": "completed",
        "output": [
            {
                "type": "reasoning",
                "id": "rs_1",
                "encrypted_content": "rsn_CIPHERTEXT",
                "summary": [{"type": "summary_text", "text": "plain summary"}]
            },
            {"type": "output_text", "text": "answer"}
        ]
    });

    V3HubProviderWireProtocol::Responses.project_response_cipher(&mut payload);

    assert!(!payload.to_string().contains("encrypted_content"));
    assert!(!payload.to_string().contains("rsn_CIPHERTEXT"));
    assert_eq!(payload["output"][0]["type"], "reasoning");
    assert_eq!(
        payload["output"][0]["summary"][0]["text"], "plain summary",
        "明文 summary 必须保留"
    );
    assert_eq!(payload["output"][1]["text"], "answer");
}

#[test]
fn resp03_strips_encrypted_content_recursively_anywhere_in_response() {
    let mut payload = json!({
        "status": "completed",
        "output": [{
            "type": "message",
            "content": [{
                "type": "reasoning",
                "encrypted_content": "rsn_NESTED",
                "content": [{"type": "reasoning_text", "text": "nested plain"}]
            }]
        }]
    });

    V3HubProviderWireProtocol::Responses.project_response_cipher(&mut payload);

    assert!(!payload.to_string().contains("encrypted_content"));
    assert!(payload.to_string().contains("nested plain"));
}

#[test]
fn resp03_noop_when_response_has_no_encrypted_content() {
    let mut payload = json!({
        "status": "completed",
        "output": [{"type": "output_text", "text": "plain"}]
    });
    let original = payload.clone();

    V3HubProviderWireProtocol::Responses.project_response_cipher(&mut payload);

    assert_eq!(payload, original);
}

#[test]
fn resp03_gpt_target_keeps_encrypted_content_but_non_gpt_strips_it() {
    use crate::hub_v1::provider_compat_shared::is_v3_gpt_canonical_model;
    use crate::refill_history::{V3RefillHistory, V3RefillScope};

    // The historical test name refers to authorized Direct request history.
    // Ordinary ciphertext must never reach a client, including single-GPT routes.
    assert!(is_v3_gpt_canonical_model("gpt-5.6-sol"));
    assert!(!is_v3_gpt_canonical_model("deepseek-v4-flash"));
    assert!(!is_v3_gpt_canonical_model("minimax-m3"));
    for (model, candidates, keep) in [
        ("gpt-5.6-sol", 1, true),
        ("gpt-5.6-sol", 2, false),
        ("deepseek-v4-flash", 1, false),
        ("minimax-m3", 1, false),
    ] {
        let retain_request_cipher = is_v3_retain_request_cipher(Some(candidates), model).unwrap();
        assert_eq!(retain_request_cipher, keep, "{model}, {candidates}");
        let source = json!({
            "id":"resp_1","model":model,"status":"completed",
            "output":[{
                "type":"reasoning","id":"rs_1","encrypted_content":"rsn_DS_CIPHERTEXT",
                "metadata":{"encrypted_content":"nested cipher"},
                "summary":[{"type":"summary_text","text":"ds summary"}]
            }]
        });
        let raw = build_v3_provider_resp_inbound_01_raw(
            source.clone(),
            V3HubEntryProtocol::Responses,
            V3HubProviderWireProtocol::Responses,
            V3HubExecutionMode::Relay,
            V3HubInvocationSource::Client,
            V3HubTransportIntent::Json,
        );
        let compat = build_provider_resp_compat_02_from_v3_provider_resp_inbound_01(raw).unwrap();
        let inbound = build_v3_hub_resp_inbound_02_from_provider_resp_compat_02(compat).unwrap();
        let governed =
            govern_v3_hub_relay_response(inbound, &V3HubRelayResponseHookProfile::empty())
                .unwrap()
                .into_governed();
        let client = governed.finalized_payload();
        assert!(!client.to_string().contains("encrypted_content"));
        assert_eq!(
            client["output"][0]["summary"],
            source["output"][0]["summary"]
        );

        // Start with a clean request. Only the registered transport hook can
        // restore the private field to a selected, same-identity request copy.
        let identity = routecodex_v3_target::V3ActiveKeyIdentity {
            provider_id: "provider".into(),
            interface_id: "responses".into(),
            model_id: model.into(),
            auth_alias: "account".into(),
        };
        let scope = V3RefillScope::Direct {
            retain_request_cipher,
        };
        let control = crate::nodes::V3RequestExecutionControl::for_isolated_tests();
        let history = V3RefillHistory::capture(identity.clone(), &source, scope);
        control
            .direct_refill_history
            .lock()
            .unwrap()
            .push((0, history));
        let clean = json!({"input": client["output"]});
        let mut wire = clean.clone();
        let hooks = crate::hooks::register_responses_direct_hooks();
        hooks
            .restore_direct_refill_history(&mut wire, &control, &identity, scope)
            .unwrap();
        let mut expected = clean.clone();
        if keep {
            expected["input"][0]["encrypted_content"] = json!("rsn_DS_CIPHERTEXT");
        }
        assert_eq!(wire, expected, "{model}, {candidates}");
        let other = routecodex_v3_target::V3ActiveKeyIdentity {
            auth_alias: "other".into(),
            ..identity
        };
        let mut switched = clean.clone();
        hooks
            .restore_direct_refill_history(&mut switched, &control, &other, scope)
            .unwrap();
        assert_eq!(switched, clean);
    }
}

#[test]
fn resp03_govern_runtime_path_strips_all_non_tool_cipher_without_typed_anthropic_source() {
    let payload_with = |encrypted: &str, summary: &str| {
        json!({
            "id": "resp_govern",
            "status": "completed",
            "output": [{
                "type": "reasoning",
                "id": "rs_1",
                "encrypted_content": encrypted,
                "metadata": {
                    "encrypted_content": "113833ee-native-cipher"
                },
                "summary": [{"type": "summary_text", "text": summary}]
            }]
        })
    };
    let build_resp02 = |payload: Value| {
        let resp01 = build_v3_provider_resp_inbound_01_raw(
            payload,
            V3HubEntryProtocol::Responses,
            V3HubProviderWireProtocol::Responses,
            V3HubExecutionMode::Relay,
            V3HubInvocationSource::Client,
            V3HubTransportIntent::Json,
        );
        let compat =
            build_provider_resp_compat_02_from_v3_provider_resp_inbound_01(resp01).unwrap();
        build_v3_hub_resp_inbound_02_from_provider_resp_compat_02(compat).unwrap()
    };
    let payload_str = |governed: &V3HubRespChatProcess03Governed| {
        serde_json::to_string(&*governed.previous.previous.previous.payload.0)
            .expect("payload serializable")
    };

    // Typed Responses source：递归剥离非工具结果的密文。
    let resp02 = build_resp02(payload_with(
        "411bd3dd-47a6-49c0-8eef-6a826f349bf6-0",
        "signed thought",
    ));
    let outcome = govern_v3_hub_relay_response(resp02, &V3HubRelayResponseHookProfile::empty())
        .expect("govern must succeed");
    let governed = outcome.into_governed();
    let payload = payload_str(&governed);
    assert!(
        !payload.contains("411bd3dd-47a6-49c0-8eef-6a826f349bf6-0"),
        "govern 运行时路径必须剥离 UUID-shaped 密文"
    );
    assert!(
        !payload.contains("113833ee-native-cipher"),
        "govern 运行时路径必须递归剥离 opaque 密文"
    );
    assert!(payload.contains("signed thought"));

    // 模型家族不影响响应侧清理。
    let resp02 = build_resp02(payload_with("rsn_GPT_CIPHER", "gpt thought"));
    let profile = V3HubRelayResponseHookProfile::empty();
    let outcome = govern_v3_hub_relay_response(resp02, &profile).expect("govern must succeed");
    let governed = outcome.into_governed();
    assert!(
        !payload_str(&governed).contains("rsn_GPT_CIPHER"),
        "Chat Process 响应必须丢弃 encrypted_content"
    );

    // 未携带 typed Anthropic source witness 时，不能按密文文本形状猜测来源；
    // 非工具结果的 encrypted_content 一律剥离。typed Anthropic source 的保留路径
    // 由 resp03_anthropic_source_witness_preserves_signature_after_canonical_projection 覆盖。
    let resp02 = build_resp02(payload_with("resp04-signature", "signed"));
    let outcome = govern_v3_hub_relay_response(resp02, &V3HubRelayResponseHookProfile::empty())
        .expect("govern must succeed");
    let governed = outcome.into_governed();
    let payload = payload_str(&governed);
    assert!(
        !payload.contains("resp04-signature"),
        "无 typed Anthropic source 时不得按形状保留密文: {payload}"
    );
    assert!(
        payload.contains("signed"),
        "明文 summary 必须保留: {payload}"
    );
}

#[test]
fn refill_decision_respects_zero_default_and_three() {
    // 0 disables
    assert_eq!(
        decide_v3_chat_process_refill(false, false, true, true, true, 0, 0),
        V3ChatProcessRefillDisposition::Deliver
    );
    // default 1: original + at most one new execution when tools are declared
    assert_eq!(
        decide_v3_chat_process_refill(false, false, true, true, true, 0, 1),
        V3ChatProcessRefillDisposition::RequestRefill
    );
    assert_eq!(
        decide_v3_chat_process_refill(false, false, true, true, true, 1, 1),
        V3ChatProcessRefillDisposition::Deliver
    );
    // 3: original + up to three
    for used in 0..3 {
        assert_eq!(
            decide_v3_chat_process_refill(false, false, true, true, true, used, 3),
            V3ChatProcessRefillDisposition::RequestRefill,
            "used={used}"
        );
    }
    assert_eq!(
        decide_v3_chat_process_refill(false, false, true, true, true, 3, 3),
        V3ChatProcessRefillDisposition::Deliver
    );
}

#[test]
fn refill_decision_stops_on_governed_tool_call() {
    assert_eq!(
        decide_v3_chat_process_refill(true, false, true, true, true, 0, 1),
        V3ChatProcessRefillDisposition::Deliver
    );
}

#[test]
fn refill_decision_stops_on_source_summary() {
    assert_eq!(
        decide_v3_chat_process_refill(false, true, true, true, true, 0, 1),
        V3ChatProcessRefillDisposition::Deliver
    );
}

#[test]
fn refill_decision_requires_a_completed_response() {
    // Only a real completed business response is refillable. `incomplete`,
    // `content_filter` and `failed` terminals are delivered as-is.
    assert_eq!(
        decide_v3_chat_process_refill(false, false, false, true, false, 0, 3),
        V3ChatProcessRefillDisposition::Deliver
    );
}

#[test]
fn refill_decision_stops_on_toolless_complete_nonempty_answer_without_changing_tool_enabled() {
    // Client declared no tools and already received a complete nonempty answer -> Deliver.
    assert_eq!(
        decide_v3_chat_process_refill(false, false, true, false, true, 0, 1),
        V3ChatProcessRefillDisposition::Deliver
    );
    // Client declared tools and received text without tool calls/summary -> RequestRefill.
    assert_eq!(
        decide_v3_chat_process_refill(false, false, true, true, true, 0, 1),
        V3ChatProcessRefillDisposition::RequestRefill
    );
    // Client declared no tools, empty answer (no deliverable content) -> not blocked by this guard.
    assert_eq!(
        decide_v3_chat_process_refill(false, false, true, false, false, 0, 1),
        V3ChatProcessRefillDisposition::RequestRefill
    );
    assert!(v3_chat_process_request_has_client_tools(&json!({
        "model": "m",
        "input": "hi",
        "tools": [{"type": "function", "name": "echo", "parameters": {"type": "object"}}]
    })));
    assert!(!v3_chat_process_request_has_client_tools(&json!({
        "model": "m",
        "input": "Reply with exactly: PING-OK",
        "tools": []
    })));
    assert!(!v3_chat_process_request_has_client_tools(&json!({
        "model": "m",
        "input": "Reply with exactly: PING-OK"
    })));
    // A follow-up turn that does not repeat the declaration is still a tool
    // request: the paired call/result can only exist because tools were declared.
    assert!(v3_chat_process_request_has_client_tools(&json!({
        "model": "m",
        "input": [
            {"type": "message", "role": "user", "content": [{"type": "input_text", "text": "call echo"}]},
            {"type": "function_call", "call_id": "call_1", "name": "echo", "arguments": "{}"},
            {"type": "function_call_output", "call_id": "call_1", "output": "ok"}
        ]
    })));
    assert!(v3_chat_process_request_has_client_tools(&json!({
        "model": "m",
        "messages": [
            {"role": "user", "content": "call echo"},
            {"role": "assistant", "content": null, "tool_calls": [{"id": "call_1", "type": "function", "function": {"name": "echo", "arguments": "{}"}}]},
            {"role": "tool", "tool_call_id": "call_1", "content": "ok"}
        ]
    })));
    assert!(v3_chat_process_request_has_client_tools(&json!({
        "model": "m",
        "messages": [
            {"role": "user", "content": [{"type": "text", "text": "call echo"}]},
            {"role": "assistant", "content": [{"type": "tool_use", "id": "call_1", "name": "echo", "input": {}}]},
            {"role": "user", "content": [{"type": "tool_result", "tool_use_id": "call_1", "content": "ok"}]}
        ]
    })));
    assert!(v3_chat_process_request_has_client_tools(&json!({
        "contents": [
            {"role": "model", "parts": [{"functionCall": {"id": "c1", "name": "read", "args": {}}}]},
            {"role": "user", "parts": [{"functionResponse": {"id": "c1", "name": "read", "response": {"output": "ok"}}}]}
        ]
    })));
    assert!(!v3_chat_process_request_has_client_tools(&json!({
        "model": "m",
        "messages": [
            {"role": "user", "content": [{"type": "text", "text": "hello"}]},
            {"role": "assistant", "content": [{"type": "text", "text": "hi"}]}
        ]
    })));
    // 放宽后仍不得把无工具历史误判为有工具：Gemini 纯文本 contents。
    assert!(!v3_chat_process_request_has_client_tools(&json!({
        "contents": [{"role": "user", "parts": [{"text": "hi"}]}]
    })));
    // 放宽后仍不得把无工具历史误判为有工具：Gemini 纯文本多轮。
    assert!(!v3_chat_process_request_has_client_tools(&json!({
        "contents": [
            {"role": "user", "parts": [{"text": "hi"}]},
            {"role": "model", "parts": [{"text": "hello"}]}
        ]
    })));
    // 放宽后仍不得把无工具历史误判为有工具：Gemini 纯文本 + tools 空数组。
    assert!(!v3_chat_process_request_has_client_tools(&json!({
        "contents": [{"role": "user", "parts": [{"text": "hi"}]}],
        "tools": []
    })));
    // 放宽后仍不得把无工具历史误判为有工具：Anthropic 原生 messages 纯文本。
    assert!(!v3_chat_process_request_has_client_tools(&json!({
        "messages": [
            {"role": "user", "content": [{"type": "text", "text": "hi"}]},
            {"role": "assistant", "content": [{"type": "text", "text": "ok"}]}
        ]
    })));
    assert!(v3_chat_process_response_has_complete_nonempty_answer(
        &json!({
            "status": "completed",
            "output": [{"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": "PING-OK"}]}]
        })
    ));
    assert!(!v3_chat_process_response_has_complete_nonempty_answer(
        &json!({
            "status": "completed",
            "output": [{"type": "reasoning", "id": "rsn_1", "summary": []}]
        })
    ));
    assert!(!v3_chat_process_response_has_complete_nonempty_answer(
        &json!({
            "status": "incomplete",
            "output": [{"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": "PING-OK"}]}]
        })
    ));
}

#[test]
fn refill_direct_tool_call_facts_use_the_shared_structural_extractor() {
    let function_call = json!({
        "output": [{
            "type": "function_call",
            "call_id": "call_1",
            "name": "echo",
            "arguments": "{}"
        }]
    });
    let calls = collect_v3_governed_response_tool_calls(&function_call).unwrap();
    assert_eq!(calls.len(), 1, "{calls:?}");
    assert_eq!(calls[0].call_id, "call_1");
    assert_eq!(calls[0].name, "echo");
    assert_eq!(calls[0].kind, V3HubRelayToolKind::Function);

    let hosted = json!({"output": [
        {"type":"vendor_call", "call_id":"vendor_1", "name":"lookup", "arguments":"{invalid"},
        {"type":"vendor_call_output", "call_id":"vendor_1", "output":"invalid parameters"}
    ]});
    let calls = collect_v3_governed_response_tool_calls(&hosted).unwrap();
    assert_eq!(calls.len(), 1, "{calls:?}");
    assert_eq!(calls[0].kind, V3HubRelayToolKind::Native);
    assert_eq!(calls[0].call_id, "vendor_1");
    assert_eq!(calls[0].name, "lookup");

    // An item carrying a call_id with a call-shaped type also counts.
    let custom_call = json!({
        "output": [{"type": "custom_tool_call", "call_id": "call_2", "name": "patch"}]
    });
    assert_eq!(
        collect_v3_governed_response_tool_calls(&custom_call)
            .unwrap()
            .len(),
        1
    );

    for ignored in [
        json!({"output": []}),
        json!({"output": [{"type": "message", "content": [{"type": "output_text", "text": "hi"}]}]}),
        // An output is not a new tool call even when it carries a call_id.
        json!({"output": [{"type": "function_call_output", "call_id": "call_1"}]}),
        json!({"output": [{"type": "reasoning", "summary": [{"type": "summary_text", "text": "t"}]}]}),
        json!({}),
    ] {
        assert!(
            collect_v3_governed_response_tool_calls(&ignored)
                .unwrap()
                .is_empty(),
            "{ignored}"
        );
    }
}

#[test]
fn refill_source_summary_requires_explicit_nonempty_reasoning_summary() {
    let with_summary =
        json!({"output":[{"type":"reasoning","summary":[{"type":"summary_text","text":"done"}]}]});
    assert!(has_v3_source_explicit_nonempty_summary(&with_summary));
    let native_chat_summary = json!({
        "choices": [{
            "index": 0,
            "message": {
                "role": "assistant",
                "reasoning": {
                    "summary": [{"type": "summary_text", "text": "provider summary"}],
                    "content": [{"type": "reasoning_text", "text": "full reasoning"}],
                    "encrypted_content": "opaque"
                },
                "content": "answer"
            },
            "finish_reason": "stop"
        }]
    });
    assert!(has_v3_source_explicit_nonempty_summary(
        &native_chat_summary
    ));
    for ignored in [
        json!({"output":[{"type":"message","content":[{"type":"output_text","text":"done"}]}]}),
        json!({"output":[{"type":"reasoning","summary":[]}]}),
        json!({"output":[{"type":"reasoning","summary":[{"type":"summary_text","text":"   "}]}]}),
        json!({"output":[{"type":"reasoning","summary":"done"}]}),
        json!({"reasoning_content":"done"}),
        json!({"output":[{"type":"reasoning","text":"reasoning body"}]}),
        json!({"choices":[{"message":{"reasoning":{"content":[{"type":"reasoning_text","text":"full reasoning only"}]}}}]}),
        json!({"choices":[{"message":{"reasoning_content":"full reasoning only"}}]}),
        json!({"choices":[{"message":{"reasoning":{"summary":[{"type":"summary_text","text":"  "}]}}}]}),
        json!({}),
    ] {
        assert!(
            !has_v3_source_explicit_nonempty_summary(&ignored),
            "{ignored}"
        );
    }
}

#[test]
fn refill_continuation_keeps_original_fields_and_appends_history_once() {
    let original = json!({
        "model": "gpt-test",
        "instructions": "help the user",
        "tools": [{"type": "function", "name": "echo"}],
        "input": [{"type": "message", "role": "user", "content": [{"type": "input_text", "text": "go"}]}]
    });
    let finalized = json!({
        "id": "resp_1",
        "status": "completed",
        "output": [
            {"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": "working"}]},
            {"type": "reasoning", "summary": [{"type": "summary_text", "text": "thinking"}]}
        ]
    });
    let continuation = build_v3_chat_process_refill_continuation_request(
        V3HubEntryProtocol::Responses,
        &original,
        &finalized,
    )
    .expect("continuation must build");
    assert_eq!(continuation["model"], json!("gpt-test"));
    assert_eq!(continuation["instructions"], json!("help the user"));
    assert_eq!(
        continuation["tools"],
        json!([{"type": "function", "name": "echo"}])
    );
    let input = continuation["input"].as_array().expect("input array");
    assert_eq!(
        input.len(),
        3,
        "original + assistant + instruction: {input:?}"
    );
    assert_eq!(input[0]["role"], json!("user"));
    assert_eq!(input[1]["role"], json!("assistant"));
    assert_eq!(
        input[1]["content"],
        json!([{"type": "output_text", "text": "working"}])
    );
    assert_eq!(input[2]["role"], json!("user"));
    assert_eq!(
        input[2]["content"][0]["text"],
        json!(V3_CHAT_PROCESS_REFILL_INSTRUCTION)
    );
}

#[test]
fn refill_continuation_preserves_provider_reasoning_and_skips_synthesized() {
    let original = json!({
        "model": "gpt-test",
        "input": []
    });
    let finalized = json!({
        "id": "resp_1",
        "status": "completed",
        "output": [
            {
                "id": "rsn_provider",
                "type": "reasoning",
                "encrypted_content": "opaque-cipher",
                "summary": [{"type": "summary_text", "text": "source summary"}]
            },
            {
                "id": "msg_1",
                "type": "message",
                "role": "assistant",
                "content": [{"type": "output_text", "text": "answer"}]
            },
            {
                "id": "rcc_reason_call_1",
                "type": "reasoning",
                "summary": [{"type": "summary_text", "text": "synthesized"}]
            },
            {
                "type": "reasoning",
                "summary": [{"type": "summary_text", "text": "anonymous"}]
            },
            {
                "id": "call_1",
                "type": "function_call",
                "call_id": "call_1",
                "name": "echo",
                "arguments": "{}"
            }
        ]
    });
    let continuation = build_v3_chat_process_refill_continuation_request(
        V3HubEntryProtocol::Responses,
        &original,
        &finalized,
    )
    .expect("continuation must build");
    let input = continuation["input"].as_array().expect("input array");
    assert_eq!(
        input.len(),
        3,
        "provider reasoning + assistant message + instruction: {input:?}"
    );
    assert_eq!(input[0]["id"], json!("rsn_provider"));
    assert_eq!(input[0]["encrypted_content"], json!("opaque-cipher"));
    assert_eq!(input[0]["summary"][0]["text"], json!("source summary"));
    assert_eq!(input[1]["role"], json!("assistant"));
    assert_eq!(input[2]["role"], json!("user"));
    assert!(
        input
            .iter()
            .all(|item| item["id"] != json!("rcc_reason_call_1")),
        "RCC-synthesized reasoning must not be replayed: {input:?}"
    );
}

#[test]
fn refill_continuation_messages_merges_same_turn_reasoning_and_assistant_message() {
    let original = json!({
        "model": "gpt-test",
        "messages": [
            {"role": "user", "content": "go"}
        ]
    });
    let finalized = json!({
        "id": "resp_messages_shape",
        "status": "completed",
        "output": [
            {
                "id": "rsn_provider_first",
                "type": "reasoning",
                "summary": [{"type": "summary_text", "text": "first summary"}],
                "encrypted_content": "cipher-first"
            },
            {
                "id": "rsn_provider_second",
                "type": "reasoning",
                "content": [{"type": "reasoning_text", "text": "second plaintext"}],
                "encrypted_content": "cipher-second"
            },
            {
                "id": "msg_answer",
                "type": "message",
                "role": "assistant",
                "content": [{"type": "output_text", "text": "answer"}]
            }
        ]
    });

    let continuation = build_v3_chat_process_refill_continuation_request(
        V3HubEntryProtocol::OpenAiChat,
        &original,
        &finalized,
    )
    .expect("messages-shaped refill continuation must build");
    let messages = continuation["messages"].as_array().expect("messages array");
    assert_eq!(
        messages.len(),
        3,
        "same-turn reasoning and assistant content must form one assistant row: {messages:?}"
    );
    assert_eq!(messages[0]["role"], json!("user"));
    let assistant = &messages[1];
    assert_eq!(assistant["role"], json!("assistant"));
    assert_eq!(
        assistant["content"],
        json!([{"type": "text", "text": "answer"}])
    );
    assert_eq!(
        assistant["reasoning_content"],
        json!("first summary\nsecond plaintext")
    );
    let ordered = assistant["routecodex_chat_extension"]["responses_reasoning_items"]
        .as_array()
        .expect("ordered reasoning items");
    assert_eq!(ordered.len(), 2, "{assistant}");
    assert_eq!(ordered[0]["id"], json!("rsn_provider_first"));
    assert_eq!(ordered[0]["encrypted_content"], json!("cipher-first"));
    assert_eq!(
        ordered[0]["summary"],
        json!([{"type": "summary_text", "text": "first summary"}])
    );
    assert_eq!(ordered[1]["id"], json!("rsn_provider_second"));
    assert_eq!(ordered[1]["encrypted_content"], json!("cipher-second"));
    assert_eq!(
        ordered[1]["content"],
        json!([{"type": "reasoning_text", "text": "second plaintext"}])
    );
    assert_eq!(messages[2]["role"], json!("user"));
    assert_eq!(
        messages[2]["content"],
        json!(V3_CHAT_PROCESS_REFILL_INSTRUCTION)
    );

    let projected =
        crate::hub_v1::request_outbound_format::build_responses_input_from_chat_messages(messages)
            .expect("merged assistant row must project to Responses input");
    let input = projected.as_array().expect("input array");
    let assistant_messages: Vec<&Value> = input
        .iter()
        .filter(|item| item["type"] == "message" && item["role"] == "assistant")
        .collect();
    assert_eq!(
        assistant_messages.len(),
        1,
        "reasoning association must not fabricate an empty assistant message: {input:?}"
    );
    assert!(
        assistant_messages[0]["content"]
            .as_array()
            .is_some_and(|parts| parts
                .iter()
                .any(|part| part["type"] == "output_text" && part["text"] == json!("answer"))),
        "{input:?}"
    );
    assert_eq!(
        assistant_messages[0]["content"],
        json!([{"type": "output_text", "text": "answer"}])
    );
}

#[test]
fn refill_continuation_normalizes_string_input_and_keeps_image_parts() {
    let original = json!({
        "model": "gpt-test",
        "input": "finish the job"
    });
    let finalized = json!({
        "output": [
            {
                "type": "message",
                "role": "assistant",
                "content": [
                    {"type": "output_text", "text": "saw it"},
                    {"type": "input_image", "image_url": "data:image/png;base64,AAAA"}
                ]
            }
        ]
    });
    let continuation = build_v3_chat_process_refill_continuation_request(
        V3HubEntryProtocol::Responses,
        &original,
        &finalized,
    )
    .expect("continuation must build");
    let input = continuation["input"].as_array().expect("input array");
    assert_eq!(input.len(), 3, "{input:?}");
    assert_eq!(input[0]["role"], json!("user"));
    assert_eq!(input[0]["content"][0]["text"], json!("finish the job"));
    assert_eq!(input[1]["role"], json!("assistant"));
    assert_eq!(
        input[1]["content"][1],
        json!({"type": "input_image", "image_url": "data:image/png;base64,AAAA"})
    );
}

#[test]
fn refill_continuation_gemini_keeps_native_parts_and_skips_empty_text() {
    let original = json!({
        "contents": [{"role": "user", "parts": [{"text": "describe"}]}],
        "generationConfig": {"maxOutputTokens": 64}
    });
    let finalized = json!({
        "id": "resp_gemini",
        "status": "completed",
        "output": [{
            "type": "message",
            "role": "assistant",
            "content": [
                {"type": "output_text", "text": "caption", "thoughtSignature": "sig-1"},
                {"type": "output_text", "text": ""},
                {"inlineData": {"mimeType": "image/png", "data": "QUJD"}}
            ]
        }]
    });
    let continuation = build_v3_chat_process_refill_continuation_request(
        V3HubEntryProtocol::Gemini,
        &original,
        &finalized,
    )
    .expect("gemini-shaped refill continuation must build");
    assert_eq!(
        continuation["generationConfig"],
        json!({"maxOutputTokens": 64}),
        "the continuation must keep the rest of the client request"
    );
    assert!(
        continuation.get("input").is_none() && continuation.get("messages").is_none(),
        "a gemini request must keep its own history representation: {continuation}"
    );
    let contents = continuation["contents"].as_array().expect("contents array");
    assert_eq!(
        contents.len(),
        3,
        "original + model + instruction: {contents:?}"
    );
    assert_eq!(contents[0]["role"], json!("user"));
    assert_eq!(contents[1]["role"], json!("model"));
    let parts = contents[1]["parts"].as_array().expect("model parts");
    assert_eq!(
        parts,
        &vec![
            json!({"text": "caption", "thoughtSignature": "sig-1"}),
            json!({"inlineData": {"mimeType": "image/png", "data": "QUJD"}}),
        ],
        "native parts and text siblings must survive, an empty text part must not: {parts:?}"
    );
    assert_eq!(contents[2]["role"], json!("user"));
    assert_eq!(
        contents[2]["parts"][0]["text"],
        json!(V3_CHAT_PROCESS_REFILL_INSTRUCTION)
    );
}

#[test]
fn refill_continuation_responses_dual_history_keeps_one_history_owner() {
    // Equivalent twins merge, so the continuation carries the accepted merged
    // history in one representation and drops the redundant `input`.
    let original = json!({
        "input": [{"type": "message", "role": "user", "content": [{"type": "input_text", "text": "go"}]}],
        "messages": [{"role": "user", "content": "go"}]
    });
    let finalized = json!({
        "id": "resp_1",
        "status": "completed",
        "output": [
            {"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": "answer"}]}
        ]
    });
    let continuation = build_v3_chat_process_refill_continuation_request(
        V3HubEntryProtocol::Responses,
        &original,
        &finalized,
    )
    .expect("dual-history continuation must build");
    let messages = continuation["messages"].as_array().expect("messages array");
    assert_eq!(
        messages.len(),
        3,
        "original + answer + instruction must extend one history: {messages:?}"
    );
    assert!(
        continuation.get("input").is_none(),
        "the redundant input must not compete with the merged history: {continuation}"
    );
    assert_eq!(messages[0]["role"], json!("user"));
    assert_eq!(messages[1]["role"], json!("assistant"));
    assert_eq!(
        messages[2]["content"],
        json!(V3_CHAT_PROCESS_REFILL_INSTRUCTION)
    );
}

#[test]
fn refill_continuation_responses_dual_history_keeps_input_side_extension() {
    // The provider-origin reasoning item exists only on the input side and is
    // folded into the assistant turn by the merge. The continuation must carry
    // that merged turn, not one raw twin.
    let original = json!({
        "input": [
            {"type": "message", "role": "user", "content": [{"type": "input_text", "text": "go"}]},
            {"type": "reasoning", "id": "rsn_opaque", "encrypted_content": "cipher-1"},
            {"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": "prior answer"}]}
        ],
        "messages": [
            {"role": "user", "content": "go"},
            {"role": "assistant", "content": "prior answer", "reasoning_content": ""}
        ]
    });
    let finalized = json!({
        "id": "resp_1",
        "status": "completed",
        "output": [
            {"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": "final answer"}]}
        ]
    });
    let continuation = build_v3_chat_process_refill_continuation_request(
        V3HubEntryProtocol::Responses,
        &original,
        &finalized,
    )
    .expect("dual-history continuation with extension must build");
    let messages = continuation["messages"].as_array().expect("messages array");
    assert!(
        continuation.get("input").is_none(),
        "the redundant input must not compete with the merged history: {continuation}"
    );
    let assistant = messages
        .iter()
        .find(|message| message["role"] == "assistant")
        .expect("prior assistant turn");
    assert_eq!(
        assistant["content"],
        json!("prior answer"),
        "the merged turn must keep the business answer: {assistant}"
    );
    assert_eq!(
        assistant["routecodex_chat_extension"]["responses_reasoning_item_id"],
        json!("rsn_opaque"),
        "the merged turn must keep the provider reasoning identity: {assistant}"
    );
    assert_eq!(
        assistant["routecodex_chat_extension"]["responses_reasoning_encrypted_content"],
        json!("cipher-1"),
        "the merged turn must keep the opaque reasoning cipher: {assistant}"
    );
    assert!(
        messages
            .iter()
            .any(|message| message.to_string().contains("final answer")),
        "the refill round must join the accepted history: {messages:?}"
    );
    assert!(
        messages.iter().any(|message| message
            .to_string()
            .contains(V3_CHAT_PROCESS_REFILL_INSTRUCTION)),
        "the continuation must carry the instruction: {messages:?}"
    );
}

#[test]
fn refill_continuation_responses_dual_history_keeps_messages_side_extension() {
    // The messages twin can carry a business extension that `input` does not.
    // Dropping the twin would lose it, so the continuation must use the merge.
    let original = json!({
        "input": [
            {"type": "message", "role": "user", "content": [{"type": "input_text", "text": "go"}]},
            {"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": "prior answer"}]}
        ],
        "messages": [
            {"role": "user", "content": "go"},
            {
                "role": "assistant",
                "content": "prior answer",
                "routecodex_chat_extension": {
                    "responses_reasoning_item_id": "rsn_twin_only",
                    "responses_reasoning_encrypted_content": "cipher-twin"
                }
            }
        ]
    });
    let finalized = json!({
        "id": "resp_1",
        "status": "completed",
        "output": [
            {"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": "final answer"}]}
        ]
    });
    let continuation = build_v3_chat_process_refill_continuation_request(
        V3HubEntryProtocol::Responses,
        &original,
        &finalized,
    )
    .expect("twin-extension continuation must build");
    let messages = continuation["messages"].as_array().expect("messages array");
    let assistant = messages
        .iter()
        .find(|message| message["role"] == "assistant")
        .expect("prior assistant turn");
    assert_eq!(
        assistant["routecodex_chat_extension"]["responses_reasoning_item_id"],
        json!("rsn_twin_only"),
        "a messages-side extension must survive: {assistant}"
    );
    assert_eq!(
        assistant["routecodex_chat_extension"]["responses_reasoning_encrypted_content"],
        json!("cipher-twin"),
        "a messages-side opaque cipher must survive: {assistant}"
    );
}

#[test]
fn refill_continuation_responses_dual_history_keeps_tool_result_shape() {
    // Inbound also accepts a Chat history plus decoded tool results. The
    // continuation must keep the paired calls together with the results.
    let original = json!({
        "input": [
            {"type": "function_call_output", "call_id": "call_1", "output": "42"}
        ],
        "messages": [
            {"role": "user", "content": "read the value"},
            {
                "role": "assistant",
                "content": null,
                "tool_calls": [{
                    "id": "call_1",
                    "type": "function",
                    "function": {"name": "read_value", "arguments": "{}"}
                }]
            }
        ]
    });
    let finalized = json!({
        "id": "resp_1",
        "status": "completed",
        "output": [
            {"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": "the value is 42"}]}
        ]
    });
    let continuation = build_v3_chat_process_refill_continuation_request(
        V3HubEntryProtocol::Responses,
        &original,
        &finalized,
    )
    .expect("tool-result continuation must build");
    let messages = continuation["messages"].as_array().expect("messages array");
    assert!(
        continuation.get("input").is_none(),
        "the redundant input must not compete with the merged history: {continuation}"
    );
    assert!(
        messages
            .iter()
            .any(|message| message["role"] == "user"
                && message.to_string().contains("read the value")),
        "the original task must survive: {messages:?}"
    );
    assert!(
        messages
            .iter()
            .any(|message| message["tool_calls"][0]["id"] == json!("call_1")),
        "the paired tool call must survive: {messages:?}"
    );
    assert!(
        messages.iter().any(|message| message["role"] == "tool"
            && message["tool_call_id"] == json!("call_1")
            && message["content"] == json!("42")),
        "the matched tool result must survive: {messages:?}"
    );
    assert!(
        messages.iter().any(|message| message
            .to_string()
            .contains(V3_CHAT_PROCESS_REFILL_INSTRUCTION)),
        "the continuation must carry the instruction: {messages:?}"
    );
}

#[test]
fn refill_continuation_responses_dual_history_keeps_additional_tools_declaration() {
    // The decoded `input` can lift tool declarations that only its items carry
    // into the canonical tool set. Dropping `input` must not drop that
    // contribution, so the continuation carries the effective canonical tools.
    let original = json!({
        "input": [
            {"type": "additional_tools", "tools": [
                {"type": "function", "name": "read_value", "parameters": {"type": "object"}}
            ]},
            {"type": "message", "role": "user", "content": [{"type": "input_text", "text": "read it"}]}
        ],
        "messages": [
            {"role": "user", "content": "read it"}
        ]
    });
    let finalized = json!({
        "id": "resp_1",
        "status": "completed",
        "output": [
            {"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": "answer"}]}
        ]
    });
    let continuation = build_v3_chat_process_refill_continuation_request(
        V3HubEntryProtocol::Responses,
        &original,
        &finalized,
    )
    .expect("additional-tools continuation must build");
    assert!(
        continuation.get("input").is_none(),
        "the redundant input must not compete with the merged history: {continuation}"
    );
    let tools = continuation["tools"].as_array().expect("tools array");
    assert!(
        tools.iter().any(|tool| tool["name"] == json!("read_value")),
        "the lifted tool declaration must survive: {tools:?}"
    );
    let messages = continuation["messages"].as_array().expect("messages array");
    assert!(
        messages.iter().any(|message| message
            .to_string()
            .contains(V3_CHAT_PROCESS_REFILL_INSTRUCTION)),
        "the continuation must carry the instruction: {messages:?}"
    );
}

#[test]
fn refill_continuation_responses_dual_history_keeps_additional_tools_refresh_order() {
    // `additional_tools` may refresh a declaration that the root `tools` array
    // already carries. The canonical tool set keeps the root declaration first
    // and the refreshing one last, so the continuation must preserve that order
    // instead of letting the stale root schema win again.
    let original = json!({
        "tools": [{
            "type": "function",
            "name": "read_value",
            "parameters": {"type": "object", "properties": {"stale": {"type": "string"}}}
        }],
        "input": [
            {"type": "additional_tools", "tools": [{
                "type": "function",
                "name": "read_value",
                "parameters": {"type": "object", "properties": {"fresh": {"type": "string"}}}
            }]},
            {"type": "message", "role": "user", "content": [{"type": "input_text", "text": "refresh"}]}
        ],
        "messages": [{"role": "user", "content": "refresh"}]
    });
    let finalized = json!({
        "id": "resp_1",
        "status": "completed",
        "output": [
            {"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": "answer"}]}
        ]
    });
    let continuation = build_v3_chat_process_refill_continuation_request(
        V3HubEntryProtocol::Responses,
        &original,
        &finalized,
    )
    .expect("additional-tools refresh continuation must build");
    let tools = continuation["tools"].as_array().expect("tools array");
    let read_value: Vec<&Value> = tools
        .iter()
        .filter(|tool| tool["name"] == json!("read_value"))
        .collect();
    assert_eq!(
        read_value.len(),
        1,
        "the superseded declaration must be removed, not left under the same identity: {tools:?}"
    );
    assert!(
        read_value[0]["parameters"]["properties"]["fresh"].is_object(),
        "the refreshing declaration must be the surviving one: {tools:?}"
    );
}

#[test]
fn refill_continuation_responses_dual_history_collapses_consecutive_refreshes() {
    // Two `additional_tools` items refresh the same identity in sequence. The
    // accepted contribution must collapse them to the final effective schema,
    // not keep superseded declarations that the next round would reject as a
    // same-source conflict.
    let original = json!({
        "input": [
            {"type": "additional_tools", "tools": [
                {"type": "function", "name": "read_value", "parameters": {"type": "object", "properties": {"old": {"type": "string"}}}}
            ]},
            {"type": "additional_tools", "tools": [
                {"type": "function", "name": "read_value", "parameters": {"type": "object", "properties": {"fresh": {"type": "string"}}}}
            ]},
            {"type": "message", "role": "user", "content": [{"type": "input_text", "text": "refresh twice"}]}
        ],
        "messages": [{"role": "user", "content": "refresh twice"}]
    });
    let finalized = json!({
        "id": "resp_1",
        "status": "completed",
        "output": [
            {"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": "answer"}]}
        ]
    });
    let continuation = build_v3_chat_process_refill_continuation_request(
        V3HubEntryProtocol::Responses,
        &original,
        &finalized,
    )
    .expect("consecutive-refresh continuation must build");
    let tools = continuation["tools"].as_array().expect("tools array");
    let read_value: Vec<&Value> = tools
        .iter()
        .filter(|tool| tool["name"] == json!("read_value"))
        .collect();
    assert_eq!(
        read_value.len(),
        1,
        "consecutive refreshes must collapse to one effective declaration: {tools:?}"
    );
    assert!(
        read_value[0]["parameters"]["properties"]["fresh"].is_object(),
        "the final declaration must survive: {tools:?}"
    );
    assert!(
        read_value[0]["parameters"]["properties"]["old"].is_null(),
        "the superseded schema must be gone: {tools:?}"
    );
}

#[test]
fn refill_continuation_responses_dual_history_keeps_hosted_declarations() {
    // Hosted declarations carry no tool identity, so the identity registry
    // never sees them. They must still reach the continuation, including when
    // they are declared next to an identity-bearing declaration.
    let original = json!({
        "input": [
            {"type": "additional_tools", "tools": [
                {"type": "function", "name": "read_value", "parameters": {"type": "object"}},
                {"type": "web_search", "search_context_size": "low"}
            ]},
            {"type": "message", "role": "user", "content": [{"type": "input_text", "text": "search it"}]}
        ],
        "messages": [{"role": "user", "content": "search it"}]
    });
    let finalized = json!({
        "id": "resp_1",
        "status": "completed",
        "output": [
            {"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": "answer"}]}
        ]
    });
    let continuation = build_v3_chat_process_refill_continuation_request(
        V3HubEntryProtocol::Responses,
        &original,
        &finalized,
    )
    .expect("hosted-declaration continuation must build");
    let tools = continuation["tools"].as_array().expect("tools array");
    assert!(
        tools.iter().any(|tool| tool["name"] == json!("read_value")),
        "the function declaration must survive: {tools:?}"
    );
    let hosted: Vec<&Value> = tools
        .iter()
        .filter(|tool| tool["type"] == json!("web_search"))
        .collect();
    assert_eq!(
        hosted.len(),
        1,
        "the hosted declaration must survive exactly once: {tools:?}"
    );
    assert_eq!(hosted[0]["search_context_size"], json!("low"));
}

#[test]
fn refill_continuation_responses_dual_history_keeps_hosted_only_declarations() {
    // Only a hosted declaration is declared. The contribution must still be
    // written; treating "no identity" as "no declarations" would drop it.
    let original = json!({
        "input": [
            {"type": "additional_tools", "tools": [
                {"type": "web_search", "search_context_size": "medium"}
            ]},
            {"type": "message", "role": "user", "content": [{"type": "input_text", "text": "search only"}]}
        ],
        "messages": [{"role": "user", "content": "search only"}]
    });
    let finalized = json!({
        "id": "resp_1",
        "status": "completed",
        "output": [
            {"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": "answer"}]}
        ]
    });
    let continuation = build_v3_chat_process_refill_continuation_request(
        V3HubEntryProtocol::Responses,
        &original,
        &finalized,
    )
    .expect("hosted-only continuation must build");
    let tools = continuation["tools"].as_array().expect("tools array");
    assert_eq!(
        tools.len(),
        1,
        "the hosted declaration must survive: {tools:?}"
    );
    assert_eq!(tools[0]["type"], json!("web_search"));
}

#[test]
fn refill_continuation_responses_dual_history_keeps_native_search_input_as_history() {
    let original = json!({
        "input": [
            {"type": "web_search", "search_context_size": "high"},
            {"type": "message", "role": "user", "content": [{"type": "input_text", "text": "lifted search"}]}
        ],
        "messages": [{"role": "user", "content": "lifted search"}]
    });
    let finalized = json!({
        "id": "resp_1",
        "status": "completed",
        "output": [
            {"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": "answer"}]}
        ]
    });
    let continuation = build_v3_chat_process_refill_continuation_request(
        V3HubEntryProtocol::Responses,
        &original,
        &finalized,
    )
    .expect("native search input remains business history during continuation");
    assert!(continuation.get("tools").is_none());
    assert!(continuation.get("messages").is_none());
    assert_eq!(continuation["input"][0], original["input"][0]);
}

#[test]
fn refill_continuation_native_history_keeps_ordinary_tool_error() {
    for is_error in [true, false] {
        let original = json!({
            "model":"MiniMax-M3",
            "max_tokens":64,
            "input": [
                {"type":"web_search_call","id":"search_1","status":"completed","action":{"type":"search","query":"value"}},
                {"type":"function_call","call_id":"call_1","name":"read_value","arguments":"{}"},
                {"type":"function_call_output","call_id":"call_1","output":"read failed"}
            ],
            "messages": [
                {"role":"assistant","content":null,"tool_calls":[{"id":"call_1","type":"function","function":{"name":"read_value","arguments":"{}"}}]},
                {"role":"tool","tool_call_id":"call_1","content":"read failed","routecodex_chat_extension":{"anthropic_tool_result_is_error":is_error}}
            ]
        });
        let accepted =
            super::super::req_inbound_02_normalized::v3_hub_responses_accepted_chat_contribution(
                &original,
            )
            .expect("initial paired history is accepted");
        assert!(accepted
            .messages
            .iter()
            .any(|message| message["tool_call_id"] == "call_1"
                && message["routecodex_chat_extension"]["anthropic_tool_result_is_error"]
                    == is_error));
        let finalized = json!({"status":"completed","output":[{"type":"message","role":"assistant","content":[{"type":"output_text","text":"retry the read"}]}]});
        let continuation = build_v3_chat_process_refill_continuation_request(
            V3HubEntryProtocol::Responses,
            &original,
            &finalized,
        )
        .expect("generic refill builds");
        assert!(continuation.get("messages").is_none());
        assert_eq!(continuation["input"][0], original["input"][0]);
        let next =
            super::super::req_inbound_02_normalized::v3_hub_responses_accepted_chat_contribution(
                &continuation,
            )
            .expect("refill re-enters normal ingress");
        let result = next
            .messages
            .iter()
            .find(|message| message["tool_call_id"] == "call_1")
            .expect("same paired ordinary result");
        assert_eq!(result["content"], "read failed");
        assert_eq!(
            result["routecodex_chat_extension"]["anthropic_tool_result_is_error"],
            is_error
        );
        assert!(next
            .messages
            .iter()
            .any(|message| message["tool_calls"][0]["id"] == "call_1"));

        for messages in [accepted.messages, next.messages] {
            let (source, _) = super::super::request_outbound_format::build_v3_anthropic_provider_request_source_from_chat_canonical_with_drops(
            &json!({"model":"MiniMax-M3","max_tokens":64,"messages":messages}),
            V3HubEntryProtocol::Responses,
        ).expect("Anthropic provider source accepts the refill history");
            let wire = super::super::encode_v3_responses_semantic_as_anthropic_request(source)
                .expect("Anthropic provider wire builds from the refill history");
            let result = wire["messages"]
                .as_array()
                .expect("Anthropic messages")
                .iter()
                .flat_map(|message| message["content"].as_array().into_iter().flatten())
                .find(|block| block["type"] == "tool_result" && block["tool_use_id"] == "call_1")
                .expect("same ordinary tool result on Anthropic wire");
            assert_eq!(result["is_error"], is_error);
            assert_eq!(result["content"], "read failed");
        }
    }
}

#[test]
fn refill_continuation_responses_history_record_does_not_revert_refresh() {
    // A `tool_search_output` history record declares the tools a past search
    // discovered; a later `additional_tools` item refreshes the same identity.
    // The continuation drops `input` and keeps the merged messages, so the
    // record survives as a Chat tool message. Resolving the continuation must
    // still yield the refreshed schema, never the stale record.
    let stale = json!([{
        "type": "function",
        "name": "read_value",
        "description": "stale discovery",
        "parameters": {"type": "object", "properties": {"old": {"type": "string"}}}
    }]);
    let original = json!({
        "input": [
            {"type": "tool_search_call", "call_id": "call_search", "arguments": {"query": "values"}},
            {"type": "tool_search_output", "call_id": "call_search", "tools": stale},
            {"type": "additional_tools", "tools": [{
                "type": "function",
                "name": "read_value",
                "description": "refreshed declaration",
                "parameters": {"type": "object", "properties": {"fresh": {"type": "string"}}}
            }]},
            {"type": "message", "role": "user", "content": [{"type": "input_text", "text": "search task"}]}
        ],
        "messages": [
            {"role": "assistant", "content": null, "tool_calls": [{
                "id": "call_search",
                "type": "function",
                "function": {"name": "tool_search", "arguments": "{\"query\":\"values\"}"}
            }]},
            {"role": "tool", "tool_call_id": "call_search", "content": stale.to_string()},
            {"role": "user", "content": "search task"}
        ]
    });
    let finalized = json!({
        "id": "resp_1",
        "status": "completed",
        "output": [
            {"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": "answer"}]}
        ]
    });
    let continuation = build_v3_chat_process_refill_continuation_request(
        V3HubEntryProtocol::Responses,
        &original,
        &finalized,
    )
    .expect("history-record continuation must build");
    assert!(
        continuation.get("input").is_none(),
        "the merged history must own the continuation: {continuation}"
    );
    let tools = continuation["tools"].as_array().expect("tools array");
    let declared: Vec<&Value> = tools
        .iter()
        .filter(|tool| tool["name"] == json!("read_value"))
        .collect();
    assert_eq!(
        declared.len(),
        1,
        "the refreshed identity must stay single: {tools:?}"
    );
    assert_eq!(
        declared[0]["parameters"]["properties"]["fresh"].is_object(),
        true,
        "the continuation must carry the refreshed schema: {tools:?}"
    );
    assert!(
        declared[0]["parameters"]["properties"]["old"].is_null(),
        "the stale record must not survive as the declaration: {tools:?}"
    );
    // Re-resolving the continuation is what the next round does; the history
    // record must not revert the refresh there either.
    let registry =
        provider_compat_core::namespace_tools::NamespaceToolIdentityRegistry::from_request(
            &continuation,
            "openai-responses",
        )
        .expect("continuation must resolve");
    let identity = registry
        .identity_for_client_path("read_value")
        .expect("the declared identity must be present");
    assert_eq!(
        identity.source["description"], "refreshed declaration",
        "re-resolution must keep the refreshed source: {continuation}"
    );
}

#[test]
fn refill_continuation_responses_ignores_foreign_contents_extension() {
    let original = json!({
        "input": "original task",
        "contents": [{"role": "user", "parts": [{"text": "extension data"}]}]
    });
    let finalized = json!({
        "id": "resp_1",
        "status": "completed",
        "output": [
            {"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": "answer"}]}
        ]
    });
    let continuation = build_v3_chat_process_refill_continuation_request(
        V3HubEntryProtocol::Responses,
        &original,
        &finalized,
    )
    .expect("responses continuation must build");
    let input = continuation["input"].as_array().expect("input array");
    assert_eq!(input.len(), 3, "original + answer + instruction: {input:?}");
    assert_eq!(input[1]["role"], json!("assistant"));
    assert_eq!(
        input[2]["content"][0]["text"],
        json!(V3_CHAT_PROCESS_REFILL_INSTRUCTION)
    );
    assert_eq!(
        continuation["contents"], original["contents"],
        "an unrelated preserved extension must not become the history owner"
    );
}

#[test]
fn refill_collect_and_merge_preserve_order_and_last_round_authority() {
    let round_one = json!({
        "id": "resp_1",
        "status": "completed",
        "output": [
            {"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": "one"}]},
            {"type": "reasoning", "summary": [{"type": "summary_text", "text": "hidden"}]},
            {"type": "function_call", "name": "nope", "call_id": "c1", "arguments": "{}"}
        ]
    });
    let collected = collect_v3_chat_process_business_output_items(&round_one);
    assert_eq!(
        collected.len(),
        3,
        "reasoning is real business content and is preserved: {collected:?}"
    );
    assert_eq!(collected[0]["content"][0]["text"], json!("one"));
    assert_eq!(collected[1]["type"], json!("reasoning"));
    assert_eq!(collected[2]["type"], json!("function_call"));

    let mut last = json!({
        "id": "resp_2",
        "status": "completed",
        "output": [
            {"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": "two"}]}
        ]
    });
    merge_v3_chat_process_refill_output_items(&mut last, &collected);
    let output = last["output"].as_array().expect("merged output");
    assert_eq!(output.len(), 4, "{output:?}");
    assert_eq!(output[0]["content"][0]["text"], json!("one"));
    assert_eq!(output[1]["type"], json!("reasoning"));
    assert_eq!(output[2]["type"], json!("function_call"));
    assert_eq!(output[3]["content"][0]["text"], json!("two"));
    assert_eq!(last["id"], json!("resp_2"), "last round id survives");
    assert_eq!(last["status"], json!("completed"));
}

#[test]
fn refill_usage_accumulation_sums_every_round_across_entry_shapes() {
    // OpenAI/Responses 2-round refill: every completed round's usage adds up, so
    // the client sees both billable prompts (input, cached) and both outputs.
    let mut openai_two_round = None;
    accumulate_v3_chat_process_refill_usage(
        &mut openai_two_round,
        Some(V3RuntimeUsageSummary {
            input_tokens: Some(123_512),
            output_tokens: Some(600),
            total_tokens: Some(124_112),
            cached_tokens: Some(512),
            cache_read_input_tokens: None,
            cache_creation_input_tokens: None,
        }),
    );
    accumulate_v3_chat_process_refill_usage(
        &mut openai_two_round,
        Some(V3RuntimeUsageSummary {
            input_tokens: Some(124_057),
            output_tokens: Some(715),
            total_tokens: Some(124_772),
            cached_tokens: Some(122_880),
            cache_read_input_tokens: None,
            cache_creation_input_tokens: None,
        }),
    );
    let summary = openai_two_round.expect("openai two-round summary");
    assert_eq!(summary.input_tokens, Some(247_569));
    assert_eq!(summary.cached_tokens, Some(123_392));
    assert_eq!(summary.output_tokens, Some(1_315));
    assert_eq!(summary.total_tokens, Some(248_884));

    // 3-round refill sums prompt, cache and output across every round.
    let mut three_round = None;
    for (input, output, total, cached) in
        [(100, 10, 110, 80), (115, 20, 135, 90), (140, 25, 165, 110)]
    {
        accumulate_v3_chat_process_refill_usage(
            &mut three_round,
            Some(V3RuntimeUsageSummary {
                input_tokens: Some(input),
                output_tokens: Some(output),
                total_tokens: Some(total),
                cached_tokens: Some(cached),
                cache_read_input_tokens: None,
                cache_creation_input_tokens: None,
            }),
        );
    }
    let summary = three_round.expect("three-round summary");
    assert_eq!(summary.input_tokens, Some(355));
    assert_eq!(summary.output_tokens, Some(55));
    assert_eq!(summary.total_tokens, Some(410));
    assert_eq!(summary.cached_tokens, Some(280));

    // Anthropic cache-split 2-round refill: uncached input, cache_read, and
    // cache_creation each sum across rounds, so the delivered usage covers
    // both provider calls instead of only the latest one.
    let mut anthropic_two_round = None;
    accumulate_v3_chat_process_refill_usage(
        &mut anthropic_two_round,
        Some(V3RuntimeUsageSummary {
            input_tokens: Some(108_786),
            output_tokens: Some(194),
            total_tokens: Some(108_980),
            cached_tokens: None,
            cache_read_input_tokens: Some(0),
            cache_creation_input_tokens: Some(1_000),
        }),
    );
    accumulate_v3_chat_process_refill_usage(
        &mut anthropic_two_round,
        Some(V3RuntimeUsageSummary {
            input_tokens: Some(3_823),
            output_tokens: Some(364),
            total_tokens: Some(4_187),
            cached_tokens: None,
            cache_read_input_tokens: Some(97_792),
            cache_creation_input_tokens: Some(0),
        }),
    );
    let summary = anthropic_two_round.expect("anthropic two-round summary");
    assert_eq!(summary.input_tokens, Some(112_609));
    assert_eq!(summary.cache_read_input_tokens, Some(97_792));
    assert_eq!(summary.cache_creation_input_tokens, Some(1_000));
    assert_eq!(summary.output_tokens, Some(558));
    assert_eq!(summary.total_tokens, Some(113_167));
}

#[test]
fn refill_usage_accumulation_never_fabricates_zero() {
    let summary = |input: Option<u64>, output: Option<u64>| V3RuntimeUsageSummary {
        input_tokens: input,
        output_tokens: output,
        ..V3RuntimeUsageSummary::default()
    };
    let mut accumulated = None;
    accumulate_v3_chat_process_refill_usage(&mut accumulated, Some(summary(Some(3), Some(4))));
    assert_eq!(accumulated.as_ref().unwrap().input_tokens, Some(3));
    assert_eq!(accumulated.as_ref().unwrap().output_tokens, Some(4));
    assert_eq!(
        accumulated.as_ref().unwrap().total_tokens,
        None,
        "the helper never invents total_tokens from input/output"
    );

    accumulate_v3_chat_process_refill_usage(&mut accumulated, Some(summary(Some(5), Some(4))));
    assert_eq!(accumulated.as_ref().unwrap().input_tokens, Some(8));
    assert_eq!(accumulated.as_ref().unwrap().output_tokens, Some(8));
    assert_eq!(accumulated.as_ref().unwrap().total_tokens, None);

    // A round missing output makes cumulative output/total unknown for the
    // whole chain, while the prompt part still sums to the observed inputs.
    accumulate_v3_chat_process_refill_usage(&mut accumulated, Some(summary(Some(1), None)));
    assert_eq!(accumulated.as_ref().unwrap().input_tokens, Some(9));
    assert_eq!(accumulated.as_ref().unwrap().output_tokens, None);
    assert_eq!(accumulated.as_ref().unwrap().total_tokens, None);

    // A first merge with missing input_tokens never writes 0.
    let mut fresh = None;
    accumulate_v3_chat_process_refill_usage(&mut fresh, Some(summary(None, Some(2))));
    assert_eq!(fresh.as_ref().unwrap().input_tokens, None);
    assert_eq!(fresh.as_ref().unwrap().output_tokens, Some(2));
    assert_eq!(fresh.as_ref().unwrap().total_tokens, None);
}

#[test]
fn refill_usage_accumulation_round_usage_missing_stays_unknown() {
    let summary = |input: Option<u64>, output: Option<u64>| V3RuntimeUsageSummary {
        input_tokens: input,
        output_tokens: output,
        ..V3RuntimeUsageSummary::default()
    };
    // A completed round with no usage at all marks the chain as observed: the
    // next round's numbers must not be adopted as the whole chain's totals.
    let mut accumulated = None;
    accumulate_v3_chat_process_refill_usage(&mut accumulated, None);
    assert!(
        accumulated.is_some(),
        "an observed round with no usage must still mark the chain as started"
    );
    accumulate_v3_chat_process_refill_usage(&mut accumulated, Some(summary(Some(10), Some(1))));
    assert_eq!(
        accumulated.as_ref().unwrap().input_tokens,
        None,
        "round-one usage must not be adopted when an earlier round lacked usage"
    );
    assert_eq!(accumulated.as_ref().unwrap().output_tokens, None);
    assert_eq!(accumulated.as_ref().unwrap().total_tokens, None);

    // None -> Some order: a completed round missing usage first keeps every
    // field unknown even after a later round reports numbers.
    let mut ordered = None;
    accumulate_v3_chat_process_refill_usage(&mut ordered, None);
    accumulate_v3_chat_process_refill_usage(&mut ordered, Some(summary(Some(10), Some(2))));
    assert_eq!(ordered.as_ref().unwrap().input_tokens, None);
    assert_eq!(ordered.as_ref().unwrap().output_tokens, None);

    // Some -> None order: usage observed first, then a round with none clears
    // every field for the chain.
    let mut reversed = None;
    accumulate_v3_chat_process_refill_usage(&mut reversed, Some(summary(Some(5), Some(3))));
    accumulate_v3_chat_process_refill_usage(&mut reversed, None);
    assert_eq!(reversed.as_ref().unwrap().input_tokens, None);
    assert_eq!(reversed.as_ref().unwrap().output_tokens, None);
    assert_eq!(reversed.as_ref().unwrap().total_tokens, None);
}

#[test]
fn refill_usage_write_back_writes_only_observed_fields() {
    let mut response = json!({
        "status": "completed",
        "usage": {"input_tokens": 1, "output_tokens": 1, "total_tokens": 2}
    });
    write_v3_chat_process_refill_usage(
        &mut response,
        &V3RuntimeUsageSummary {
            input_tokens: Some(7),
            output_tokens: None,
            total_tokens: None,
            cached_tokens: None,
            cache_read_input_tokens: None,
            cache_creation_input_tokens: None,
        },
    );
    let usage = response["usage"].as_object().expect("usage object");
    assert_eq!(usage["input_tokens"], json!(7));
    assert!(
        !usage.contains_key("output_tokens"),
        "missing round field must not be fabricated: {usage:?}"
    );
    assert!(!usage.contains_key("total_tokens"));

    let mut empty = json!({"status": "completed"});
    write_v3_chat_process_refill_usage(&mut empty, &V3RuntimeUsageSummary::default());
    assert!(
        !empty.as_object().expect("object").contains_key("usage"),
        "all-missing usage must keep usage absent: {empty}"
    );
}

/// A round whose canonical business text is a bare `output_text` item still
/// carries the answer the next round has to continue.
///
/// The OpenAI Chat provider canonicalization emits assistant text as a bare
/// `output_text` row (the same row every other canonical shape wraps inside a
/// `message` item's `content`). A continuation that only folds `message` items
/// silently drops that text, so the refill round re-asks the original question
/// without the answer it must continue. Each entry representation reads the
/// same normalized item.
#[test]
fn refill_continuation_keeps_bare_output_text_answer_for_every_entry() {
    let finalized = json!({
        "id": "resp_bare_text",
        "status": "completed",
        "output": [{"type": "output_text", "text": "ok"}]
    });
    // Chat and Anthropic entries replay the answer as an assistant message.
    for (entry, history_key) in [
        (V3HubEntryProtocol::OpenAiChat, "messages"),
        (V3HubEntryProtocol::Anthropic, "messages"),
    ] {
        let original = json!({
            "messages": [{"role": "user", "content": "hello"}],
            "max_tokens": 64
        });
        let continuation =
            build_v3_chat_process_refill_continuation_request(entry, &original, &finalized)
                .expect("messages-shaped refill continuation must build");
        let messages = continuation[history_key]
            .as_array()
            .expect("messages array");
        assert_eq!(
            messages.len(),
            3,
            "{entry:?} continuation must be original + answer + instruction: {continuation}"
        );
        assert_eq!(messages[1]["role"], json!("assistant"));
        assert!(
            messages[1].to_string().contains("ok") && messages[1].get("tool_calls").is_none(),
            "{entry:?} continuation must carry the answer the next round continues: {messages:?}"
        );
        assert_eq!(messages[2]["role"], json!("user"));
        assert!(
            messages[2]
                .to_string()
                .contains(V3_CHAT_PROCESS_REFILL_INSTRUCTION),
            "{entry:?} continuation must carry the instruction: {messages:?}"
        );
    }
    // The Gemini entry replays it as a model turn of the native shape.
    let gemini_original = json!({
        "contents": [{"role": "user", "parts": [{"text": "hello"}]}],
        "generationConfig": {"maxOutputTokens": 64}
    });
    let continuation = build_v3_chat_process_refill_continuation_request(
        V3HubEntryProtocol::Gemini,
        &gemini_original,
        &finalized,
    )
    .expect("gemini-shaped refill continuation must build");
    let contents = continuation["contents"].as_array().expect("contents array");
    assert_eq!(
        contents.len(),
        3,
        "original + model + instruction: {contents:?}"
    );
    assert_eq!(contents[1]["role"], json!("model"));
    assert_eq!(contents[1]["parts"], json!([{"text": "ok"}]));
    assert_eq!(contents[2]["role"], json!("user"));
    assert!(contents[2]
        .to_string()
        .contains(V3_CHAT_PROCESS_REFILL_INSTRUCTION));
    // The Responses entry replays it as assistant `input` content.
    let responses_original = json!({
        "input": [{"type": "message", "role": "user", "content": [{"type": "input_text", "text": "hello"}]}],
        "max_output_tokens": 64
    });
    let continuation = build_v3_chat_process_refill_continuation_request(
        V3HubEntryProtocol::Responses,
        &responses_original,
        &finalized,
    )
    .expect("responses-shaped refill continuation must build");
    let input = continuation["input"].as_array().expect("input array");
    assert_eq!(
        input.len(),
        3,
        "original + answer + instruction: {continuation}"
    );
    assert_eq!(input[1]["role"], json!("assistant"));
    assert_eq!(
        input[1]["content"],
        json!([{"type": "output_text", "text": "ok"}])
    );
    assert!(input[2]
        .to_string()
        .contains(V3_CHAT_PROCESS_REFILL_INSTRUCTION));
}
