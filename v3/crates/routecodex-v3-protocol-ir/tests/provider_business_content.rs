use routecodex_v3_protocol_ir::provider_business_content::*;
use serde_json::{json, Value};

fn parse(data: &str) -> Value {
    serde_json::from_str(data).expect("fixture must be JSON")
}

fn deliverable(protocol: ProviderBusinessProtocol, data: &str) -> bool {
    provider_attempt_has_deliverable_business_content(protocol, &parse(data))
}

#[test]
fn anthropic_event_facts_distinguish_text_from_tool_arguments() {
    for text in ["   ", "\u{200b}"] {
        assert!(!provider_event_has_deliverable_business_content(
            ProviderBusinessProtocol::Anthropic,
            &json!({"type":"content_block_delta","delta":{"type":"text_delta","text":text}}),
        ));
    }
    for delta in [
        json!({"type":"text_delta","text":"visible"}),
        json!({"type":"input_json_delta","partial_json":" "}),
    ] {
        assert!(provider_event_has_deliverable_business_content(
            ProviderBusinessProtocol::Anthropic,
            &json!({"type":"content_block_delta","delta":delta}),
        ));
    }
}

#[test]
fn untyped_responses_metadata_is_not_a_business_result_but_opaque_content_is() {
    let protocol = ProviderBusinessProtocol::Responses;
    for (item, expected) in [
        (json!({"metadata":{"trace":"sample"}}), false),
        (
            json!({"id":"opaque","usage":{"tokens":1},"role":"assistant","status":"done","output_index":0}),
            false,
        ),
        (
            json!({"metadata":{"trace":"sample"},"extension":{"result":42}}),
            true,
        ),
    ] {
        let response = json!({"status":"completed","output":[item]});
        assert_eq!(
            provider_attempt_has_deliverable_business_content(protocol, &response),
            expected,
            "{response}"
        );
        let event = json!({"type":"response.output_item.done","item":item});
        let mut facts = ProviderAttemptBusinessContent::default();
        facts.observe_event(protocol, &event);
        assert_eq!(
            facts.has_deliverable_business_content(),
            expected,
            "{event}"
        );
    }
}

#[test]
fn shared_predicate_reads_complete_attempt_business_content() {
    // Responses: accumulated text carrier or output item is deliverable, a
    // legal content_filter terminal is deliverable, and an empty output is
    // empty. A shape without the canonical output array is not the empty
    // shape and is left deliverable.
    assert!(!deliverable(
        ProviderBusinessProtocol::Responses,
        r#"{"id":"resp_empty","status":"completed","output":[]}"#
    ));
    assert!(deliverable(
        ProviderBusinessProtocol::Responses,
        r#"{"id":"resp_text","status":"completed","output_text":"hi"}"#
    ));
    assert!(deliverable(
        ProviderBusinessProtocol::Responses,
        r#"{"id":"resp_call","status":"completed","output":[{"type":"function_call","call_id":"c1","name":"lookup","arguments":"{}"}]}"#
    ));
    assert!(deliverable(
        ProviderBusinessProtocol::Responses,
        r#"{"id":"resp_filter","status":"incomplete","incomplete_details":{"reason":"content_filter"},"output":[]}"#
    ));
    assert!(!deliverable(
        ProviderBusinessProtocol::Responses,
        r#"{"id":"resp_shell","status":"completed"}"#
    ));

    // OpenAI Chat: content_filter and tool_calls are deliverable; an empty stop
    // choice is empty.
    assert!(!deliverable(
        ProviderBusinessProtocol::OpenAiChat,
        r#"{"choices":[{"message":{"role":"assistant","content":""},"finish_reason":"stop"}]}"#
    ));
    assert!(deliverable(
        ProviderBusinessProtocol::OpenAiChat,
        r#"{"choices":[{"message":{"role":"assistant","content":""},"finish_reason":"content_filter"}]}"#
    ));
    assert!(deliverable(
        ProviderBusinessProtocol::OpenAiChat,
        r#"{"choices":[{"message":{"role":"assistant","content":null,"tool_calls":[{"id":"c1","type":"function","function":{"name":"lookup","arguments":"{}"}}]},"finish_reason":"tool_calls"}]}"#
    ));

    // Anthropic shares the Responses adapter because the relay materializer
    // already projects the complete message to the canonical Responses shape.
    assert!(!deliverable(
        ProviderBusinessProtocol::Anthropic,
        r#"{"id":"msg_empty","status":"completed","output":[]}"#
    ));
    assert!(deliverable(
        ProviderBusinessProtocol::Anthropic,
        r#"{"id":"msg_text","status":"completed","output":[{"type":"message","content":[{"type":"output_text","text":"done"}]}]}"#
    ));

    // Gemini: a business part is deliverable; empty parts are empty; a
    // non-canonical shape is left deliverable.
    assert!(!deliverable(
        ProviderBusinessProtocol::Gemini,
        r#"{"candidates":[{"content":{"role":"model","parts":[]},"finishReason":"STOP"}]}"#
    ));
    assert!(!deliverable(
        ProviderBusinessProtocol::Gemini,
        r#"{"candidates":[]}"#
    ));
    assert!(deliverable(
        ProviderBusinessProtocol::Gemini,
        r#"{"candidates":[{"content":{"role":"model","parts":[{"text":"hi"}]},"finishReason":"STOP"}]}"#
    ));
    assert!(deliverable(
        ProviderBusinessProtocol::Gemini,
        r#"{"candidates":[{"content":{"role":"model","parts":[{"functionCall":{"name":"lookup","args":{}}}]},"finishReason":"STOP"}]}"#
    ));
    assert!(!deliverable(
        ProviderBusinessProtocol::Gemini,
        r#"{"usageMetadata":{"totalTokenCount":0}}"#
    ));
}

#[test]
fn anthropic_raw_json_boundary_distinguishes_empty_from_business() {
    let empty = parse(r#"{"id":"m","type":"message","content":[],"stop_reason":"end_turn"}"#);
    assert!(!provider_json_attempt_has_deliverable_business_content(
        ProviderBusinessProtocol::Anthropic,
        &empty
    ));
    let text = parse(
        r#"{"id":"m","type":"message","content":[{"type":"text","text":"done"}],"stop_reason":"end_turn"}"#,
    );
    assert!(provider_json_attempt_has_deliverable_business_content(
        ProviderBusinessProtocol::Anthropic,
        &text
    ));
    assert!(provider_json_attempt_has_deliverable_business_content(
        ProviderBusinessProtocol::OpenAiImages,
        &json!({"data":[{"url":"https://example.invalid/image.png"}]})
    ));
    assert!(!provider_json_attempt_has_deliverable_business_content(
        ProviderBusinessProtocol::OpenAiImages,
        &json!({"data":[]})
    ));
}

#[test]
fn empty_provider_attempt_failure_includes_openai_chat_shape_summary() {
    let body = json!({
        "choices": [{
            "index": 0,
            "finish_reason": "stop",
            "message": {
                "role": "assistant",
                "content": "",
                "reasoning_content": "thinking only"
            }
        }]
    });
    let msg =
        empty_provider_attempt_failure_reason(ProviderBusinessProtocol::OpenAiChat, Some(&body));
    assert!(msg.contains("no deliverable business content"), "{msg}");
    assert!(
        msg.contains(
            "choices=1 finish_reason=stop content_chars=0 reasoning_chars=13 tool_calls=0"
        ),
        "{msg}"
    );
}

#[test]
fn empty_provider_attempt_failure_includes_responses_and_anthropic_shape_summaries() {
    let responses_body = json!({
        "type": "response.completed",
        "response": {
            "status": "completed",
            "output": [{
                "type": "reasoning",
                "summary": [{"type": "summary_text", "text": "plan"}],
                "content": [{"type": "reasoning_text", "text": "think"}]
            }]
        }
    });
    let responses_msg = empty_provider_attempt_failure_reason(
        ProviderBusinessProtocol::Responses,
        Some(&responses_body),
    );
    assert!(
        responses_msg.contains(
            "status=completed incomplete_reason=none output_items=1 item_types=reasoning reasoning_chars=9"
        ),
        "{responses_msg}"
    );

    let anthropic_body = json!({
        "type": "message",
        "stop_reason": "end_turn",
        "content": [{"type": "thinking", "thinking": "reason"}]
    });
    let anthropic_msg = empty_provider_attempt_failure_reason(
        ProviderBusinessProtocol::Anthropic,
        Some(&anthropic_body),
    );
    assert!(
        anthropic_msg.contains(
            "stop_reason=end_turn content_blocks=1 block_types=thinking thinking_chars=6"
        ),
        "{anthropic_msg}"
    );
    assert_eq!(
        empty_provider_attempt_failure_reason(ProviderBusinessProtocol::Gemini, None),
        "provider returned a complete Gemini response with no deliverable business content"
    );
}

#[test]
fn deliverable_terminal_table_admits_output_cap_truncation_and_rejects_normal_empty() {
    // OpenAI Chat: length / max_tokens / max_output_tokens are deliverable
    // even when only reasoning_content is present; stop remains empty.
    for reason in ["length", "max_tokens", "max_output_tokens"] {
        let body = json!({
            "choices": [{
                "index": 0,
                "finish_reason": reason,
                "message": {
                    "role": "assistant",
                    "content": "",
                    "reasoning_content": "thinking hard"
                }
            }]
        });
        assert!(
            provider_attempt_has_deliverable_business_content(
                ProviderBusinessProtocol::OpenAiChat,
                &body,
            ),
            "OpenAiChat finish_reason={reason} must be deliverable"
        );
        let event = json!({
            "object": "chat.completion.chunk",
            "choices": [{"index": 0, "delta": {}, "finish_reason": reason}]
        });
        assert!(
            provider_event_has_deliverable_business_content(
                ProviderBusinessProtocol::OpenAiChat,
                &event,
            ),
            "OpenAiChat SSE finish_reason={reason} must be deliverable"
        );
    }
    let normal_stop = json!({
        "choices": [{
            "index": 0,
            "finish_reason": "stop",
            "message": {
                "role": "assistant",
                "content": "",
                "reasoning_content": "thinking only"
            }
        }]
    });
    assert!(!provider_attempt_has_deliverable_business_content(
        ProviderBusinessProtocol::OpenAiChat,
        &normal_stop,
    ));

    // Responses: incomplete/max_output_tokens is deliverable; completed
    // reasoning-only is not.
    let responses_truncated = json!({
        "id": "resp_cap",
        "status": "incomplete",
        "incomplete_details": {"reason": "max_output_tokens"},
        "output": [{"type": "reasoning", "summary": [{"type": "summary_text", "text": "plan"}]}]
    });
    assert!(provider_attempt_has_deliverable_business_content(
        ProviderBusinessProtocol::Responses,
        &responses_truncated,
    ));
    let responses_completed_empty = json!({
        "id": "resp_done",
        "status": "completed",
        "output": [{"type": "reasoning", "summary": [{"type": "summary_text", "text": "plan"}]}]
    });
    assert!(!provider_attempt_has_deliverable_business_content(
        ProviderBusinessProtocol::Responses,
        &responses_completed_empty,
    ));

    // Anthropic: stop_reason=max_tokens is deliverable (JSON and SSE); end_turn
    // thinking-only is not.
    let anthropic_truncated = json!({
        "id": "msg_cap",
        "type": "message",
        "stop_reason": "max_tokens",
        "content": [{"type": "thinking", "thinking": "reason"}]
    });
    assert!(provider_json_attempt_has_deliverable_business_content(
        ProviderBusinessProtocol::Anthropic,
        &anthropic_truncated,
    ));
    let anthropic_delta = json!({
        "type": "message_delta",
        "delta": {"stop_reason": "max_tokens"}
    });
    assert!(provider_event_has_deliverable_business_content(
        ProviderBusinessProtocol::Anthropic,
        &anthropic_delta,
    ));
    let anthropic_end_turn = json!({
        "id": "msg_end",
        "type": "message",
        "stop_reason": "end_turn",
        "content": [{"type": "thinking", "thinking": "reason"}]
    });
    assert!(!provider_json_attempt_has_deliverable_business_content(
        ProviderBusinessProtocol::Anthropic,
        &anthropic_end_turn,
    ));
}

#[test]
fn source_aware_admission_preserves_anthropic_projected_output_cap_truncation() {
    let projected_empty_cap = json!({
        "status": "incomplete",
        "incomplete_details": {"reason": "max_output_tokens"},
        "output": []
    });
    assert!(!provider_attempt_has_deliverable_business_content(
        ProviderBusinessProtocol::Responses,
        &projected_empty_cap,
    ));
    assert!(!provider_json_attempt_has_deliverable_business_content(
        ProviderBusinessProtocol::Responses,
        &projected_empty_cap,
    ));
    assert!(
        provider_attempt_has_deliverable_business_content_for_source(
            ProviderBusinessProtocol::Anthropic,
            ProviderBusinessProtocol::Responses,
            &projected_empty_cap,
        )
    );
    assert!(
        provider_json_attempt_has_deliverable_business_content_for_source(
            ProviderBusinessProtocol::Anthropic,
            ProviderBusinessProtocol::Responses,
            &projected_empty_cap,
        )
    );
    assert!(
        !provider_attempt_has_deliverable_business_content_for_source(
            ProviderBusinessProtocol::OpenAiChat,
            ProviderBusinessProtocol::Responses,
            &projected_empty_cap,
        )
    );
}

#[test]
fn gemini_business_content_judges_parts_filters_and_prompt_feedback() {
    assert!(gemini_prompt_feedback_is_terminal(&json!({
        "promptFeedback": {"blockReason": "SAFETY"}
    })));
    assert!(gemini_attempt_has_deliverable_business_content(&json!({
        "promptFeedback": {"blockReason": "SAFETY"}
    })));
    assert!(gemini_candidate_finish_reason_is_filter(Some("SAFETY")));
    assert!(!gemini_candidate_finish_reason_is_filter(Some("STOP")));
    assert!(gemini_attempt_has_deliverable_business_content(&json!({
        "candidates": [{"finishReason": "SAFETY", "content": {"parts": []}}]
    })));
    assert!(gemini_attempt_has_deliverable_business_content(&json!({
        "candidates": [{"content": {"parts": [{"inlineData": {"mimeType": "image/png", "data": "AA=="}}]}, "finishReason": "STOP"}]
    })));
    assert!(gemini_attempt_has_deliverable_business_content(&json!({
        "candidates": [{"content": {"parts": [{"extensionResult": {"ok": true}}]}, "finishReason": "STOP"}]
    })));
    assert!(!gemini_attempt_has_deliverable_business_content(&json!({
        "candidates": [{"content": {"parts": [{"thought": true, "text": "internal"}]}, "finishReason": "STOP"}]
    })));
    assert!(!gemini_attempt_has_deliverable_business_content(&json!({
        "candidates": [{"content": {"parts": [{"text": "   "}]}, "finishReason": "STOP"}]
    })));
}

#[test]
fn responses_event_facts_let_reasoning_ride_output_cap_but_not_authorize_completion() {
    let protocol = ProviderBusinessProtocol::Responses;
    let mut reasoning_only = ProviderAttemptBusinessContent::default();
    reasoning_only.observe_event(
        protocol,
        &json!({"type":"response.reasoning_text.delta","delta":"plan"}),
    );
    assert!(!reasoning_only.has_deliverable_business_content());
    let completed = json!({
        "type": "response.completed",
        "response": {"status": "completed", "output": []}
    });
    reasoning_only.observe_event(protocol, &completed);
    assert!(!reasoning_only.has_deliverable_business_content());

    let reasoning_item_event = json!({
        "type": "response.output_item.added",
        "item": {
            "type": "reasoning",
            "summary": [{"type": "summary_text", "text": "plan"}]
        }
    });
    let mut truncated = ProviderAttemptBusinessContent::default();
    truncated.observe_event(protocol, &reasoning_item_event);
    truncated.observe_event(
        protocol,
        &json!({
            "type": "response.incomplete",
            "response": {
                "status": "incomplete",
                "incomplete_details": {"reason": "max_output_tokens"},
                "output": []
            }
        }),
    );
    assert!(truncated.has_deliverable_business_content());

    let mut zero_payload = ProviderAttemptBusinessContent::default();
    zero_payload.observe_event(
        protocol,
        &json!({
            "type": "response.incomplete",
            "response": {
                "status": "incomplete",
                "incomplete_details": {"reason": "max_output_tokens"},
                "output": []
            }
        }),
    );
    assert!(!zero_payload.has_deliverable_business_content());
}

#[test]
fn compact_summary_requires_visible_usable_output_text() {
    assert!(responses_compact_summary_completed(&json!({
        "status": "completed",
        "incomplete_details": null,
        "output_text": "summary"
    })));
    assert!(responses_compact_summary_completed(&json!({
        "status": "completed",
        "incomplete_details": null,
        "output": [{
            "type": "message",
            "status": "completed",
            "content": [{"type": "output_text", "status": "completed", "text": "summary"}]
        }]
    })));
    assert!(!responses_compact_summary_completed(&json!({
        "status": "completed",
        "incomplete_details": null,
        "output": [{
            "type": "message",
            "status": "in_progress",
            "content": [{"type": "output_text", "status": "completed", "text": "summary"}]
        }]
    })));
    assert!(!responses_compact_summary_completed(&json!({
        "status": "completed",
        "incomplete_details": null,
        "output": [{"type": "reasoning", "summary": [{"type": "summary_text", "text": "plan"}]}]
    })));
    assert!(!responses_compact_summary_completed(&json!({
        "status": "incomplete",
        "incomplete_details": {"reason": "max_output_tokens"},
        "output_text": "summary"
    })));
    assert!(has_visible_content("visible"));
    assert!(!has_visible_content(" \n\t\u{200b}"));
}
