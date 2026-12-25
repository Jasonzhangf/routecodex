use super::super::V3HubProviderWireProtocol;
use super::*;

fn record_v3_provider_sse_json_frame(
    fields: &[SseField],
    stream_observation: &V3RuntimeStreamObservation,
) -> Result<(), String> {
    let data = collect_v3_provider_sse_json_data(fields);
    if is_v3_provider_sse_keepalive_text(&data) {
        return Ok(());
    }
    let Some(event) = parse_v3_provider_sse_json_data(&data)? else {
        return Ok(());
    };
    record_v3_provider_sse_json_event_for_protocol(
        &event,
        stream_observation,
        V3HubProviderWireProtocol::Responses,
    )
}

#[test]
fn responses_precommit_classification_is_protocol_owned() {
    let classify = |data| {
        classify_v3_provider_sse_json_data(V3HubProviderWireProtocol::Responses, data)
            .expect("Responses frame must classify")
    };
    assert_eq!(
        classify(r#"{"type":"response.created","response":{"id":"resp_1","output":[]}}"#),
        Some(V3ProviderResponsesJsonFrameOutcome::ContinueBuffering)
    );
    assert_eq!(
        classify(r#"{"type":"response.output_text.delta","delta":"hello"}"#),
        Some(V3ProviderResponsesJsonFrameOutcome::StartClientStream)
    );
    assert_eq!(
        classify(r#"{"type":"response.completed","response":{"id":"resp_1","output":[]}}"#),
        Some(V3ProviderResponsesJsonFrameOutcome::TerminalWithoutOutput)
    );
    assert_eq!(
        classify(r#"{"type":"response.completed","response":{"id":"resp_1"}}"#),
        Some(V3ProviderResponsesJsonFrameOutcome::TerminalWithoutOutput)
    );
    assert_eq!(
        classify(
            r#"{"type":"response.completed","response":{"id":"resp_1","output":[{"type":"output_text","text":"done"}]}}"#
        ),
        Some(V3ProviderResponsesJsonFrameOutcome::Terminal)
    );
    assert_eq!(
        classify(
            r#"{"type":"response.completed","response":{"id":"resp_1","output":[{"type":"function_call","call_id":"call_1","name":"lookup","arguments":"{}"}]}}"#
        ),
        Some(V3ProviderResponsesJsonFrameOutcome::Terminal)
    );
    assert_eq!(
        classify(
            r#"{"type":"response.error","error":{"code":"upstream_error","message":"bad upstream"}}"#
        ),
        Some(V3ProviderResponsesJsonFrameOutcome::Failure {
            code: "upstream_error".to_string(),
            message: "bad upstream".to_string(),
        })
    );
    assert_eq!(classify("ping"), None);
}

#[test]
fn responses_accepts_codex_rate_limits_extension_without_dropping_frame() {
    let data = r#"{"type":"codex.rate_limits","rate_limits":{"primary":{"used_percent":12}}}"#;
    assert_eq!(
        classify_v3_provider_sse_json_data(V3HubProviderWireProtocol::Responses, data)
            .expect("provider extension event must remain valid inbound data"),
        Some(V3ProviderResponsesJsonFrameOutcome::ContinueBuffering)
    );
    let normalized = normalize_v3_provider_sse_json_data_with_event_name(
        V3HubProviderWireProtocol::Responses,
        data,
        Some("codex.rate_limits"),
    )
    .expect("provider extension frame must normalize");
    assert_eq!(normalized, data);
}

#[test]
fn responses_accepts_provider_owned_responsesapi_extension_without_terminal() {
    let data = r#"{"type":"responsesapi.websocket_timing","elapsed_ms":12}"#;
    assert_eq!(
        classify_v3_provider_responses_json_event(&serde_json::from_str(data).unwrap()),
        Ok(V3ProviderResponsesJsonFrameOutcome::ContinueBuffering)
    );
}

#[test]
fn unknown_responses_extension_namespace_continues_buffering_without_commit() {
    let data = serde_json::json!({"type":"provider_private.websocket_timing"});
    let outcome = classify_v3_provider_responses_json_event(&data)
        .expect("unknown non-error provider namespace must not abort stream");
    assert_eq!(
        outcome,
        V3ProviderResponsesJsonFrameOutcome::ContinueBuffering
    );
}

#[test]
fn responses_accepts_codex_response_metadata_extension_without_dropping_frame() {
    // `codex.response.metadata` is a registered provider extension, not a
    // standard Responses event, and must not be classified as unregistered.
    let data = r#"{"type":"codex.response.metadata","metadata":{"request_id":"req_1"}}"#;
    assert_eq!(
        classify_v3_provider_responses_json_event(&serde_json::from_str(data).unwrap())
            .expect("registered codex.response.metadata extension must classify"),
        V3ProviderResponsesJsonFrameOutcome::ContinueBuffering
    );
    let normalized = normalize_v3_provider_sse_json_data_with_event_name(
        V3HubProviderWireProtocol::Responses,
        data,
        Some("codex.response.metadata"),
    )
    .expect("registered provider extension frame must normalize");
    assert_eq!(normalized, data);
}

#[test]
fn responses_accepts_standard_response_metadata_extension_without_dropping_frame() {
    // `response.metadata` is the provider `devsail` emits on
    // `http://devsail.site/v1` (api=responses, model `gpt-6.1-terra`). It is
    // a standard-Responses-shaped, provider-owned metadata frame that
    // carries no client-visible output. It must classify as a registered
    // inbound extension (mirroring `codex.response.metadata`) instead of
    // aborting an otherwise valid upstream stream with
    // `provider_response_sse_event_invalid`.
    let data = r#"{"type":"response.metadata","sequence_number":6,"response_id":"resp_x","metadata":{"openai_chatgpt_moderation_metadata":{"prompt":{}}}}"#;
    assert_eq!(
        classify_v3_provider_responses_json_event(&serde_json::from_str(data).unwrap())
            .expect("registered response.metadata extension must classify"),
        V3ProviderResponsesJsonFrameOutcome::ContinueBuffering
    );
    // Metadata must never certify a semantic first frame: ContinueBuffering
    // is the only accepted outcome, never StartClientStream/Terminal.
    let normalized = normalize_v3_provider_sse_json_data_with_event_name(
        V3HubProviderWireProtocol::Responses,
        data,
        Some("response.metadata"),
    )
    .expect("registered provider extension frame must normalize");
    assert_eq!(normalized, data);
}

#[test]
fn responses_unknown_response_metadata_sibling_continues_buffering_without_commit() {
    for data in [
        r#"{"type":"response.metadat","sequence_number":6}"#,
        r#"{"type":"provider_private.websocket_timing"}"#,
    ] {
        let outcome =
            classify_v3_provider_responses_json_event(&serde_json::from_str(data).unwrap())
                .expect("unknown non-error provider event must not abort stream");
        assert_eq!(
            outcome,
            V3ProviderResponsesJsonFrameOutcome::ContinueBuffering,
            "unknown non-error event must neither start client stream nor terminate {data}"
        );
    }
}

#[test]
fn responses_unknown_codex_extension_namespace_continues_buffering_without_commit() {
    let data = serde_json::json!({"type":"codex.response.metadat"});
    let outcome = classify_v3_provider_responses_json_event(&data)
        .expect("unknown non-error codex extension must not abort stream");
    assert_eq!(
        outcome,
        V3ProviderResponsesJsonFrameOutcome::ContinueBuffering
    );
}

#[test]
fn responses_extension_without_terminal_does_not_fake_success() {
    let data = r#"{"type":"codex.rate_limits","rate_limits":{}}"#;
    assert_eq!(
        classify_v3_provider_sse_json_data(V3HubProviderWireProtocol::Responses, data)
            .expect("extension frame itself is valid"),
        Some(V3ProviderResponsesJsonFrameOutcome::ContinueBuffering)
    );
}

#[test]
fn direct_observation_normalizes_structured_function_call_arguments_before_terminal_check() {
    let data = r#"{"type":"response.completed","response":{"id":"resp_1","output":[{"type":"function_call","call_id":"call_1","name":"apply_patch","arguments":{"patch":"*** Begin Patch"}}]}}"#;
    let normalized = normalize_v3_provider_sse_json_data_with_event_name(
        V3HubProviderWireProtocol::Responses,
        data,
        None,
    )
    .expect("structured function_call arguments must be normalized");
    assert_eq!(
        classify_v3_provider_sse_json_data(V3HubProviderWireProtocol::Responses, &normalized)
            .expect("normalized terminal event must classify"),
        Some(V3ProviderResponsesJsonFrameOutcome::Terminal)
    );
}

#[test]
fn non_object_json_frames_are_transport_only_for_precommit() {
    for data in [
        r#"null"#,
        r#""provider-control""#,
        r#"["provider-control"]"#,
    ] {
        let outcome =
            classify_v3_provider_sse_json_data(V3HubProviderWireProtocol::Responses, data)
                .expect("non-object transport frame must not be a semantic error");
        assert_eq!(outcome, None, "unexpected semantic outcome for {data}");
    }
}

#[test]
fn responses_reasoning_content_part_events_are_registered() {
    let classify = |data| {
        classify_v3_provider_sse_json_data(V3HubProviderWireProtocol::Responses, data)
            .expect("Responses reasoning content part must classify")
    };
    assert_eq!(
        classify(
            r#"{"type":"response.content_part.added","part":{"type":"reasoning_text","text":"thinking"}}"#
        ),
        Some(V3ProviderResponsesJsonFrameOutcome::StartClientStream)
    );
    assert_eq!(
        classify(
            r#"{"type":"response.content_part.added","part":{"type":"summary_text","text":"summary"}}"#
        ),
        Some(V3ProviderResponsesJsonFrameOutcome::StartClientStream)
    );
    assert_eq!(
        classify(
            r#"{"type":"response.content_part.added","part":{"type":"reasoning_text","text":""}}"#
        ),
        Some(V3ProviderResponsesJsonFrameOutcome::ContinueBuffering)
    );
}

#[test]
fn responses_encrypted_content_part_is_non_visible_until_response_governance() {
    let classify = |data| {
        classify_v3_provider_sse_json_data(V3HubProviderWireProtocol::Responses, data)
            .expect("Responses encrypted_content part must classify")
    };
    assert_eq!(
        classify(
            r#"{"type":"response.output_item.done","item":{"type":"message","id":"msg_cipher","content":[{"type":"encrypted_content","data":"cipher"}]}}"#
        ),
        Some(V3ProviderResponsesJsonFrameOutcome::ContinueBuffering)
    );
    assert_eq!(
        classify(
            r#"{"type":"response.output_item.done","item":{"type":"message","id":"msg_visible","content":[{"type":"output_text","text":"visible"},{"type":"encrypted_content","data":"cipher"}]}}"#
        ),
        Some(V3ProviderResponsesJsonFrameOutcome::StartClientStream)
    );
}

#[test]
fn responses_ping_event_is_keepalive() {
    assert_eq!(
        classify_v3_provider_sse_json_data(
            V3HubProviderWireProtocol::Responses,
            r#"{"type":"ping"}"#,
        )
        .expect("Responses ping must remain a keepalive"),
        None
    );
}

#[test]
fn responses_reasoning_text_terminal_regression_is_registered() {
    let reasoning_item = r#"{"type":"reasoning","id":"reasoning_1","status":"incomplete","content":[{"type":"reasoning_text","text":"We need answer exactly."}],"summary":[],"encrypted_content":"cipher-1"}"#;
    let item_done = format!(
        r#"{{"type":"response.output_item.done","output_index":0,"item":{reasoning_item}}}"#
    );
    assert_eq!(
        classify_v3_provider_sse_json_data(V3HubProviderWireProtocol::Responses, &item_done,)
            .expect("reasoning_text output item must remain a registered Responses event"),
        Some(V3ProviderResponsesJsonFrameOutcome::StartClientStream)
    );

    let completed = format!(
        r#"{{"type":"response.completed","response":{{"id":"resp_reasoning","status":"completed","output":[{reasoning_item}]}}}}"#
    );
    assert_eq!(
        classify_v3_provider_sse_json_data(V3HubProviderWireProtocol::Responses, &completed,)
            .expect("reasoning_text terminal must not become provider_response_sse_event_invalid"),
        Some(V3ProviderResponsesJsonFrameOutcome::Terminal)
    );
}

#[test]
fn anthropic_precommit_classification_is_protocol_owned() {
    let classify = |data| {
        classify_v3_provider_sse_json_data(V3HubProviderWireProtocol::Anthropic, data)
            .expect("Anthropic frame must classify")
    };
    assert_eq!(
        classify(
            r#"{"type":"message_start","message":{"id":"msg_1","type":"message","role":"assistant","content":[]}}"#
        ),
        Some(V3ProviderResponsesJsonFrameOutcome::ContinueBuffering)
    );
    assert_eq!(
        classify(
            r#"{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"hello"}}"#
        ),
        Some(V3ProviderResponsesJsonFrameOutcome::StartClientStream)
    );
    assert_eq!(
        classify(r#"{"type":"message_stop"}"#),
        Some(V3ProviderResponsesJsonFrameOutcome::TerminalWithoutOutput)
    );
    assert_eq!(
        classify(r#"{"type":"error","error":{"type":"overloaded_error","message":"try later"}}"#),
        Some(V3ProviderResponsesJsonFrameOutcome::Failure {
            code: "overloaded_error".to_string(),
            message: "try later".to_string(),
        })
    );
    assert_eq!(classify(r#"{"type":"ping"}"#), None);

    // Canonical 52eb92d fixture (`usage-cache-writes-chat-entry`): a
    // `message_start` that omits `message.content`, a real `OK` text
    // delta, a usage-bearing `message_delta`, then `message_stop`.  Every
    // frame keeps its native outcome, so the omitted content neither
    // becomes a provider failure nor hides the later business delta.
    let canonical_fixture = [
        (
            r#"{"type":"message_start","message":{"id":"m1","type":"message","role":"assistant","usage":{"input_tokens":10,"cache_creation_input_tokens":6416,"cache_read_input_tokens":0,"cache_creation":{"ephemeral_5m_input_tokens":0,"ephemeral_1h_input_tokens":6416},"output_tokens":4}}}"#,
            V3ProviderResponsesJsonFrameOutcome::ContinueBuffering,
        ),
        (
            r#"{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"OK"}}"#,
            V3ProviderResponsesJsonFrameOutcome::StartClientStream,
        ),
        (
            r#"{"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"input_tokens":10,"cache_creation_input_tokens":6416,"cache_read_input_tokens":0,"output_tokens":40}}"#,
            V3ProviderResponsesJsonFrameOutcome::ContinueBuffering,
        ),
        (
            r#"{"type":"message_stop"}"#,
            V3ProviderResponsesJsonFrameOutcome::TerminalWithoutOutput,
        ),
    ];
    for (data, expected) in canonical_fixture {
        assert_eq!(
            classify(data),
            Some(expected),
            "canonical 52eb92d fixture frame must keep its native outcome: {data}"
        );
    }

    // Focused boundaries for the removed `message_start.message.content`
    // admission.  Absent or explicit-null content carries no output yet;
    // supplied content is observed as business data and never rejected.
    for no_content in [
        r#"{"type":"message_start","message":{"id":"msg_absent","type":"message","role":"assistant"}}"#,
        r#"{"type":"message_start","message":{"id":"msg_null","content":null}}"#,
    ] {
        assert_eq!(
            classify(no_content),
            Some(V3ProviderResponsesJsonFrameOutcome::ContinueBuffering),
            "missing/null message_start content is no output yet: {no_content}"
        );
    }
    for supplied_content in [
        r#"{"type":"message_start","message":{"id":"msg_object","content":{"type":"text","text":"hi"}}}"#,
        r#"{"type":"message_start","message":{"id":"msg_string","content":"provider text"}}"#,
        r#"{"type":"message_start","message":{"id":"msg_block","content":[{"type":"text","text":"hi"}]}}"#,
    ] {
        assert_eq!(
            classify(supplied_content),
            Some(V3ProviderResponsesJsonFrameOutcome::StartClientStream),
            "supplied message_start content is observed business data: {supplied_content}"
        );
    }
    // The `message` object is still required; only the content array
    // admission was removed.
    assert!(classify_v3_provider_sse_json_data(
        V3HubProviderWireProtocol::Anthropic,
        r#"{"type":"message_start"}"#
    )
    .is_err());
}

#[test]
fn openai_chat_precommit_classification_is_protocol_owned() {
    let classify = |data| {
        classify_v3_provider_sse_json_data(V3HubProviderWireProtocol::OpenAiChat, data)
            .expect("OpenAI Chat frame must classify")
    };
    assert_eq!(
        classify(
            r#"{"id":"chatcmpl_1","object":"chat.completion.chunk","choices":[{"index":0,"delta":{"role":"assistant"},"finish_reason":null}]}"#
        ),
        Some(V3ProviderResponsesJsonFrameOutcome::ContinueBuffering)
    );
    assert_eq!(
        classify(
            r#"{"id":"chatcmpl_1","object":"chat.completion.chunk","choices":[{"index":0,"delta":{"content":"hello"},"finish_reason":null}]}"#
        ),
        Some(V3ProviderResponsesJsonFrameOutcome::StartClientStream)
    );
    assert_eq!(
        classify(
            r#"{"id":"chatcmpl_1","object":"chat.completion.chunk","choices":[{"index":0,"delta":{"content":"hello"},"finish_reason":""}]}"#
        ),
        Some(V3ProviderResponsesJsonFrameOutcome::StartClientStream)
    );
    assert_eq!(
        classify(
            r#"{"id":"chatcmpl_1","object":"chat.completion.chunk","choices":[{"index":0,"delta":{"content":"hello"},"finish_reason":"  "}]}"#
        ),
        Some(V3ProviderResponsesJsonFrameOutcome::StartClientStream)
    );
    assert_eq!(
        classify(
            r#"{"id":"chatcmpl_1","object":"chat.completion.chunk","choices":[{"index":0,"delta":{},"finish_reason":"stop"}]}"#
        ),
        Some(V3ProviderResponsesJsonFrameOutcome::TerminalWithoutOutput)
    );
    assert_eq!(
        classify(r#"{"error":{"code":"rate_limit","message":"slow down"}}"#),
        Some(V3ProviderResponsesJsonFrameOutcome::Failure {
            code: "rate_limit".to_string(),
            message: "slow down".to_string(),
        })
    );
    assert_eq!(
        classify(r#"{"id":"chatcmpl_1","object":"chat.completion.chunk","choices":[]}"#),
        None
    );
}

#[test]
fn protocol_classifier_rejects_foreign_event_shapes_without_reclassification() {
    let error = classify_v3_provider_sse_json_data(
        V3HubProviderWireProtocol::Responses,
        r#"{"type":"message_start","message":{"content":[]}}"#,
    )
    .expect_err("Anthropic frame must not be reclassified on a Responses direct path");
    assert!(error.contains("Responses"), "unexpected error: {error}");

    let error = classify_v3_provider_sse_json_data(
        V3HubProviderWireProtocol::Anthropic,
        r#"{"type":"response.output_text.delta","delta":"foreign"}"#,
    )
    .expect_err("Responses frame must not be reclassified on an Anthropic direct path");
    assert!(error.contains("Anthropic"), "unexpected error: {error}");

    let error = classify_v3_provider_sse_json_data(
        V3HubProviderWireProtocol::OpenAiChat,
        r#"{"type":"response.output_text.delta","delta":"foreign"}"#,
    )
    .expect_err("Responses frame must not be reclassified on a Chat direct path");
    assert!(error.contains("OpenAI Chat"), "unexpected error: {error}");
}

#[test]
fn json_type_is_the_only_semantic_source() {
    let outcome = classify_v3_provider_sse_json_data(
            V3HubProviderWireProtocol::Responses,
            r#"{"type":"response.completed","response":{"id":"resp_1","output":[{"type":"message","content":[{"type":"output_text","text":"done"}]}]}}"#,
        )
        .expect("JSON type must classify terminal data");
    assert_eq!(outcome, Some(V3ProviderResponsesJsonFrameOutcome::Terminal));
}

#[test]
fn json_error_events_are_provider_failures_before_stream_commit() {
    for event_type in ["error", "response.error"] {
        let data = format!(
            r#"{{"type":"{event_type}","error":{{"code":"upstream_error","message":"bad upstream"}}}}"#
        );
        assert_eq!(
            classify_v3_provider_sse_json_data(V3HubProviderWireProtocol::Responses, &data)
                .expect("JSON error event must classify"),
            Some(V3ProviderResponsesJsonFrameOutcome::Failure {
                code: "upstream_error".to_string(),
                message: "bad upstream".to_string(),
            })
        );
    }
}

#[test]
fn json_ping_event_is_transport_keepalive() {
    assert_eq!(
        classify_v3_provider_sse_json_data(
            V3HubProviderWireProtocol::Responses,
            r#"{"type":"ping"}"#,
        )
        .expect("JSON ping must remain a keepalive"),
        None,
    );
}

#[test]
fn empty_output_item_lifecycle_frames_do_not_authorize_client_commit() {
    for data in [
        r#"{"type":"response.output_item.added","output_index":0,"item":{"type":"message","status":"in_progress","content":[]}}"#,
        r#"{"type":"response.output_item.added","output_index":0,"item":{"type":"reasoning","status":"in_progress","content":[],"summary":[]}}"#,
    ] {
        assert_eq!(
            classify_v3_provider_sse_json_data(V3HubProviderWireProtocol::Responses, data)
                .expect("empty lifecycle frame must classify"),
            Some(V3ProviderResponsesJsonFrameOutcome::ContinueBuffering),
            "empty output item must remain precommit: {data}"
        );
    }
}

#[test]
fn non_empty_output_items_remain_client_commit_authority() {
    for data in [
        r#"{"type":"response.output_item.added","output_index":0,"item":{"type":"message","status":"in_progress","content":[{"type":"output_text","text":"hello"}]}}"#,
        r#"{"type":"response.output_item.added","output_index":0,"item":{"type":"function_call","status":"in_progress","call_id":"call_1","name":"tool","arguments":""}}"#,
    ] {
        assert_eq!(
            classify_v3_provider_sse_json_data(V3HubProviderWireProtocol::Responses, data)
                .expect("non-empty output item must classify"),
            Some(V3ProviderResponsesJsonFrameOutcome::StartClientStream),
            "business output must authorize streaming: {data}"
        );
    }
}

#[test]
fn responses_function_call_output_is_preserved_business_data() {
    let item = r#"{"type":"function_call_output","call_id":"call_output","output":{"receipt":"ok","encrypted_content":"business-cipher","nested":{"opaque":"keep"}}}"#;
    let item_done =
        format!(r#"{{"type":"response.output_item.done","output_index":3,"item":{item}}}"#);
    assert_eq!(
        classify_v3_provider_sse_json_data(V3HubProviderWireProtocol::Responses, &item_done)
            .expect("function_call_output output item must remain valid business data"),
        Some(V3ProviderResponsesJsonFrameOutcome::StartClientStream)
    );

    let completed = format!(
        r#"{{"type":"response.completed","response":{{"id":"resp_output","status":"completed","output":[{item}]}}}}"#
    );
    assert_eq!(
        classify_v3_provider_sse_json_data(V3HubProviderWireProtocol::Responses, &completed)
            .expect("completed response with function_call_output must remain business data"),
        Some(V3ProviderResponsesJsonFrameOutcome::Terminal)
    );
}

#[test]
fn missing_type_without_frame_event_still_fails_fast() {
    let error = classify_v3_provider_sse_json_data(
        V3HubProviderWireProtocol::Responses,
        r#"{"id":"resp_1"}"#,
    )
    .expect_err("data without type must fail fast");
    assert!(
        error.contains("requires a non-empty type"),
        "unexpected error: {error}"
    );
}

#[test]
fn protocol_classifier_accepts_openai_chat_chunk_without_type() {
    let outcome = classify_v3_provider_sse_json_data(
            V3HubProviderWireProtocol::OpenAiChat,
            r#"{"id":"chatcmpl_1","object":"chat.completion.chunk","choices":[{"index":0,"delta":{"content":"hi"},"finish_reason":null}]}"#,
        )
        .expect("OpenAI Chat chunks do not require a Responses type");
    assert_eq!(
        outcome,
        Some(V3ProviderResponsesJsonFrameOutcome::StartClientStream)
    );
}

#[test]
fn protocol_classifier_treats_empty_choices_chat_chunk_as_keepalive() {
    let outcome = classify_v3_provider_sse_json_data(
        V3HubProviderWireProtocol::OpenAiChat,
        r#"{"id":"chatcmpl_1","object":"chat.completion.chunk","choices":[]}"#,
    )
    .expect("empty-choices settlement chunk must classify");
    assert_eq!(
        outcome, None,
        "empty choices carries no content/usage semantics and is keepalive-only"
    );
}

#[test]
fn protocol_classifier_rejects_unrecognized_json_without_type() {
    let error = classify_v3_provider_sse_json_data(
        V3HubProviderWireProtocol::Responses,
        r#"{"id":"resp_1"}"#,
    )
    .expect_err("Responses provider JSON must have a type");
    assert!(error.contains("Responses"));
}

#[test]
fn protocol_classifier_rejects_malformed_chat_choices_shape() {
    for payload in [
        r#"{"object":"chat.completion.chunk","choices":null}"#,
        r#"{"object":"chat.completion.chunk","choices":{}}"#,
    ] {
        let error =
            classify_v3_provider_sse_json_data(V3HubProviderWireProtocol::OpenAiChat, payload)
                .expect_err("malformed Chat choices must fail before stream commit");
        assert!(error.contains("choices array"));
    }
}

#[test]
fn string_value_raw_control_characters_are_repaired_not_rejected() {
    // SSE 多行 data 拼接后字符串值内的原始换行/控制字符（reasoning 文本
    // 常见形态）：修复转义后必须解析成功且值语义不变。
    let data =
        "{\"type\":\"response.output_text.delta\",\"delta\":\"first line\nsecond\tline\u{1}tail\"}";
    let value = parse_v3_provider_sse_json_data(data)
        .expect("string-value raw control characters must be repaired");
    assert_eq!(value.unwrap()["delta"], "first line\nsecond\tline\u{1}tail");
}

#[test]
fn raw_control_characters_inside_multi_line_data_frame_are_repaired() {
    // 上游把字符串内换行未转义发成多行 SSE data（join 后 line 2 开头
    // 在字符串值内）——网关必须修复而不是拒绝。
    let data = "{\"type\":\"response.completed\",\"response\":{\"status\":\"completed\",\"reasoning\":\"plan\nstep two\"}}";
    let value = parse_v3_provider_sse_json_data(data)
        .expect("multi-line data frame with raw newline inside string must be repaired");
    assert_eq!(
        value.unwrap().pointer("/response/reasoning").unwrap(),
        "plan\nstep two"
    );
}

#[test]
fn provider_json_continuation_without_data_prefix_is_preserved() {
    let fields = vec![
        SseField::Named {
            name: "data".to_string(),
            value: r#"{"type":"response.output_text.delta","delta":"first"#.to_string(),
        },
        SseField::Named {
            name: r#"second"}"#.to_string(),
            value: String::new(),
        },
    ];
    let data = collect_v3_provider_sse_json_data(&fields);
    let value = parse_v3_provider_sse_json_data(&data)
        .expect("JSON continuation without data prefix must be recoverable")
        .expect("continuation must contain an event");
    assert_eq!(value["delta"], "first\nsecond");
}

#[test]
fn keepalive_candidate_prefilters_ordinary_provider_frames() {
    let fields = vec![SseField::Named {
        name: "data".to_string(),
        value: r#"{"type":"response.output_text.delta","delta":"hello"}"#.to_string(),
    }];
    assert!(!is_v3_provider_sse_keepalive_candidate(
        &fields,
        r#"{"type":"response.output_text.delta","delta":"hello"}"#
    ));
    assert!(is_v3_provider_sse_keepalive_candidate(
        &fields,
        r#"{"type":"ping"}"#
    ));
    assert!(is_v3_provider_sse_keepalive_candidate(&fields, " null "));
    let event_fields = vec![SseField::Named {
        name: "event".to_string(),
        value: "keepalive".to_string(),
    }];
    assert!(is_v3_provider_sse_keepalive_candidate(
        &event_fields,
        "not-json"
    ));
}

#[test]
fn single_data_field_is_borrowed_without_copying_json() {
    let value = r#"{"type":"response.completed"}"#;
    let fields = vec![SseField::Named {
        name: "data".to_string(),
        value: value.to_string(),
    }];
    let data = collect_v3_provider_sse_json_data_cow(&fields);
    assert!(matches!(data, std::borrow::Cow::Borrowed(_)));
    assert_eq!(data.as_ref(), value);
}

#[test]
fn multi_data_fields_are_joined_into_owned_buffer() {
    let fields = vec![
        SseField::Named {
            name: "data".to_string(),
            value: r#"{"type":"response.output_text.delta","#.to_string(),
        },
        SseField::Named {
            name: "data".to_string(),
            value: r#""delta":"ok"}"#.to_string(),
        },
    ];
    let data = collect_v3_provider_sse_json_data_cow(&fields);
    assert!(matches!(data, std::borrow::Cow::Owned(_)));
    assert_eq!(
        data.as_ref(),
        "{\"type\":\"response.output_text.delta\",\n\"delta\":\"ok\"}"
    );
}

#[test]
fn ordinary_unknown_sse_field_is_not_promoted_to_provider_json() {
    let fields = vec![
        SseField::Named {
            name: "event".to_string(),
            value: "response.output_text.delta".to_string(),
        },
        SseField::Named {
            name: "data".to_string(),
            value: r#"{"type":"response.completed"}"#.to_string(),
        },
        SseField::Named {
            name: "id".to_string(),
            value: "provider-event-1".to_string(),
        },
    ];
    assert_eq!(
        collect_v3_provider_sse_json_data(&fields),
        r#"{"type":"response.completed"}"#
    );
}

fn observe_direct_responses_frame(data: &str) -> V3RuntimeStreamObservation {
    let observation = V3RuntimeStreamObservation::default();
    record_v3_provider_sse_json_frame(
        &[SseField::Named {
            name: "data".to_owned(),
            value: data.to_owned(),
        }],
        &observation,
    )
    .expect("Direct Responses observation must accept the completed event");
    observation
}

#[test]
fn direct_responses_sse_observer_defers_missing_reason_until_governed_result() {
    for data in [
        r#"{"type":"response.completed","response":{"status":"completed","output":[{"type":"message","content":[{"type":"output_text","text":"ok"}]}]}}"#,
        r#"{"type":"response.completed","response":{"status":"completed","output":[{"type":"function_call","call_id":"call_1","name":"echo","arguments":"{}"}]}}"#,
    ] {
        let observation = observe_direct_responses_frame(data);
        assert_eq!(
            observation.snapshot().unwrap().finish_reason,
            None,
            "{data}"
        );
    }
}

#[test]
fn direct_responses_conflicting_status_keeps_typed_terminal_failure() {
    let observation = observe_direct_responses_frame(
        r#"{"type":"response.completed","response":{"status":"incomplete","output":[]}}"#,
    );
    assert!(matches!(
        observation.semantic_terminal().unwrap(),
        Some(crate::hub_v1::V3RuntimeSemanticTerminal::Failure)
    ));
    let snapshot = observation.snapshot().unwrap();
    assert_eq!(snapshot.response_status.as_deref(), Some("incomplete"));
    assert_eq!(snapshot.finish_reason, None);
}

#[test]
fn direct_responses_complete_native_tool_outranks_every_text_shape() {
    for tool_type in ["function_call", "custom_tool_call"] {
        let response = serde_json::json!({
            "status":"completed", "output_text":"I'll check",
            "output":[
                {"type":"message","status":"completed","content":[{"type":"output_text","text":"Checking"}]},
                {"type":tool_type,"status":"completed","call_id":"call_mixed","name":"echo","arguments":"{}","input":"ping"}
            ]
        });
        assert_eq!(
            v3_direct_responses_finish_reason(&response).as_deref(),
            Some("tool_calls")
        );
        let event = serde_json::json!({"type":"response.completed","response":response});
        let observation = observe_direct_responses_frame(&event.to_string());
        assert_eq!(
            observation.snapshot().unwrap().finish_reason.as_deref(),
            None,
            "pre-hook observation must not infer a missing reason"
        );
    }
}

#[test]
fn direct_responses_status_only_requires_action_keeps_reason_absent() {
    let observation = observe_direct_responses_frame(
        r#"{"type":"response.requires_action","response":{"status":"requires_action","output":[{"type":"function_call","call_id":"call_pending","name":"lookup","arguments":"{}"}]}}"#,
    );
    let snapshot = observation.snapshot().unwrap();
    assert_eq!(snapshot.response_status.as_deref(), Some("requires_action"));
    assert_eq!(
        observation.semantic_terminal().unwrap(),
        Some(crate::hub_v1::V3RuntimeSemanticTerminal::Success)
    );
    assert_eq!(snapshot.finish_reason, None);
    record_v3_provider_sse_json_frame(
            &[SseField::Named {
                name: "data".to_owned(),
                value: r#"{"type":"response.completed","response":{"status":"completed","output":[{"type":"web_search_call","status":"completed"}]}}"#.to_owned(),
            }],
            &observation,
        )
        .unwrap();
    assert_eq!(observation.snapshot().unwrap().finish_reason, None);
}

#[test]
fn direct_responses_stop_requires_completed_visible_text() {
    for payload in [
        serde_json::json!({
            "status":"completed",
            "output_text":"top-level text"
        }),
        serde_json::json!({
            "status":"completed",
            "output":[{"type":"message","content":[{"type":"output_text","text":"nested text"}]}]
        }),
    ] {
        assert_eq!(
            v3_direct_responses_finish_reason(&payload).as_deref(),
            Some("stop"),
            "{payload}"
        );
    }
    for payload in [
        serde_json::json!({
            "status":"completed",
            "output":[{"type":"message","status":"incomplete","content":[{"type":"output_text","text":"unfinished"}]}]
        }),
        serde_json::json!({
            "status":"completed",
            "output":[{"type":"output_text","status":"in_progress","text":"unfinished"}]
        }),
        serde_json::json!({
            "status":"completed",
            "output_text":""
        }),
        serde_json::json!({
            "status":"completed",
            "output":[
                {"type":"message","status":"incomplete","content":[{"type":"output_text","text":"unfinished"}]},
                {"type":"refusal","refusal":"blocked by policy"}
            ]
        }),
        serde_json::json!({
            "status":"completed",
            "output":[
                {"type":"output_text","text":"   "},
                {"type":"function_call_output","call_id":"call_result","output":"ok"}
            ]
        }),
    ] {
        assert_eq!(
            v3_direct_responses_finish_reason(&payload),
            None,
            "{payload}"
        );
    }
}

#[test]
fn direct_responses_completed_text_without_finish_reason_defers_stop() {
    let observation = observe_direct_responses_frame(
        r#"{"type":"response.completed","response":{"status":"completed","output":[{"type":"message","content":[{"type":"output_text","text":"ok"}]}]}}"#,
    );
    let snapshot = observation.snapshot().expect("observation snapshot");
    assert_eq!(snapshot.response_status.as_deref(), Some("completed"));
    assert_eq!(snapshot.finish_reason, None);
}

#[test]
fn direct_responses_explicit_reason_overrides_inferred_tool_reason_exactly() {
    let observation = observe_direct_responses_frame(
        r#"{"type":"response.completed","response":{"output":[{"type":"function_call","status":"completed","call_id":"c","name":"echo","arguments":"{}"}]}}"#,
    );
    observation
        .record_direct_responses_payload_observation(&serde_json::json!({
            "type":"response.completed", "finish_reason":" outer vendor reason ",
            "response":{"finish_reason":"nested", "status":"completed"}
        }))
        .unwrap();
    assert_eq!(
        observation.snapshot().unwrap().finish_reason.as_deref(),
        Some(" outer vendor reason ")
    );
    assert_eq!(
        v3_direct_responses_finish_reason(&serde_json::json!({
            "finish_reason":" outer vendor reason ", "response":{"finish_reason":"nested"}
        }))
        .as_deref(),
        Some(" outer vendor reason ")
    );
}

#[test]
fn direct_responses_hosted_results_and_unfinished_tools_do_not_infer_stop() {
    for item in [
        serde_json::json!({"type":"web_search_call","status":"completed"}),
        serde_json::json!({"type":"function_call_output","call_id":"c","output":"ok"}),
        serde_json::json!({"type":"function_call","status":"in_progress","call_id":"c","name":"echo","arguments":"{}"}),
        serde_json::json!({"type":"custom_tool_call","status":"incomplete","call_id":"c","name":"echo","input":"ok"}),
    ] {
        let payload = serde_json::json!({"type":"response.completed","response":{"status":"completed","output":[item]}});
        assert_eq!(
            v3_direct_responses_finish_reason(&payload),
            None,
            "{payload}"
        );
    }
}

#[test]
fn direct_responses_completed_tool_call_without_finish_reason_defers_tool_calls() {
    for item in [
        r#"{"type":"function_call","call_id":"call_function","name":"lookup","arguments":"{}"}"#,
        r#"{"type":"custom_tool_call","call_id":"call_custom","name":"patch","input":"diff"}"#,
    ] {
        let data = format!(
            r#"{{"type":"response.completed","response":{{"status":"completed","output":[{item}]}}}}"#
        );
        let observation = observe_direct_responses_frame(&data);
        let snapshot = observation.snapshot().expect("observation snapshot");
        assert_eq!(snapshot.finish_reason, None, "{item}");
    }
}

#[test]
fn direct_responses_completed_preserves_explicit_finish_reason() {
    let observation = observe_direct_responses_frame(
        r#"{"type":"response.completed","response":{"status":"completed","finish_reason":"content_filter","output":[{"type":"function_call","call_id":"call_filtered","name":"lookup","arguments":"{}"}]}}"#,
    );
    let snapshot = observation.snapshot().expect("observation snapshot");
    assert_eq!(snapshot.finish_reason.as_deref(), Some("content_filter"));
}

#[test]
fn direct_responses_completed_preserves_outer_explicit_finish_reason() {
    let observation = observe_direct_responses_frame(
        r#"{"type":"response.completed","finish_reason":"length","response":{"status":"completed","output":[{"type":"function_call","call_id":"call_length","name":"lookup","arguments":"{}"}]}}"#,
    );
    let snapshot = observation.snapshot().expect("observation snapshot");
    assert_eq!(snapshot.finish_reason.as_deref(), Some("length"));
}

#[test]
fn direct_responses_completed_preserves_explicit_nested_alias() {
    let observation = observe_direct_responses_frame(
        r#"{"type":"response.completed","response":{"status":"completed","stopReason":"length","output":[{"type":"function_call","call_id":"call_length","name":"lookup","arguments":"{}"}]}}"#,
    );
    let snapshot = observation.snapshot().expect("observation snapshot");
    assert_eq!(snapshot.finish_reason.as_deref(), Some("length"));
}

#[test]
fn direct_responses_completed_keeps_earlier_explicit_reason() {
    let observation = V3RuntimeStreamObservation::default();
    record_v3_provider_sse_json_frame(
        &[SseField::Named {
            name: "data".to_owned(),
            value: r#"{"type":"message_delta","delta":{"stop_reason":"tool_use"}}"#.to_owned(),
        }],
        &observation,
    )
    .expect("explicit source reason must record");
    record_v3_provider_sse_json_frame(
            &[SseField::Named {
                name: "data".to_owned(),
                value: r#"{"type":"response.completed","response":{"status":"completed","output":[{"type":"function_call","call_id":"call_exact","name":"lookup","arguments":"{}"}]}}"#.to_owned(),
            }],
            &observation,
        )
        .expect("completed observation must record");
    let snapshot = observation.snapshot().expect("observation snapshot");
    assert_eq!(snapshot.finish_reason.as_deref(), Some("tool_use"));
}

#[test]
fn direct_responses_json_body_completed_text_records_stop() {
    let observation = V3RuntimeStreamObservation::default();
    observation
        .record_direct_responses_payload_observation(&serde_json::json!({
            "status": "completed",
            "output": [{"type": "message", "content": [{"type": "output_text", "text": "ok"}]}]
        }))
        .expect("Direct JSON body observation must record");
    let snapshot = observation.snapshot().expect("observation snapshot");
    assert_eq!(snapshot.finish_reason.as_deref(), Some("stop"));
}

#[test]
fn direct_responses_observation_does_not_mutate_provider_payloads() {
    let json_body = serde_json::json!({
        "id":"resp_observation_immutable",
        "status":"completed",
        "output":[{"type":"message","content":[{"type":"output_text","text":"exact text"}]}]
    });
    let json_before = json_body.clone();
    V3RuntimeStreamObservation::default()
        .record_direct_responses_payload_observation(&json_body)
        .expect("JSON observation");
    assert_eq!(json_body, json_before);

    let sse_data = r#"{"type":"response.completed","response":{"id":"resp_sse_immutable","status":"completed","output":[{"type":"message","content":[{"type":"output_text","text":"exact text"}]}]}}"#;
    let sse_before = sse_data.to_owned();
    let observation = V3RuntimeStreamObservation::default();
    record_v3_provider_sse_json_frame(
        &[SseField::Named {
            name: "data".to_owned(),
            value: sse_data.to_owned(),
        }],
        &observation,
    )
    .expect("SSE observation");
    assert_eq!(sse_data, sse_before);
    assert_eq!(observation.snapshot().unwrap().finish_reason, None);
}

#[test]
fn direct_responses_completed_event_without_status_infers_from_output() {
    for (output, expected) in [
        (
            r#"{"type":"message","content":[{"type":"output_text","text":"ok"}]}"#,
            "stop",
        ),
        (
            r#"{"type":"function_call","call_id":"call_exact","name":"lookup","arguments":"{}"}"#,
            "tool_calls",
        ),
    ] {
        let observation = observe_direct_responses_frame(&format!(
            r#"{{"type":"response.completed","response":{{"output":[{output}]}}}}"#
        ));
        let snapshot = observation.snapshot().expect("observation snapshot");
        assert_eq!(snapshot.response_status.as_deref(), Some("completed"));
        assert_eq!(snapshot.finish_reason, None);
        let terminal = serde_json::json!({
            "type":"response.completed",
            "response":{"output":[serde_json::from_str::<serde_json::Value>(output).unwrap()]}
        });
        assert_eq!(
            v3_direct_responses_finish_reason(&terminal).as_deref(),
            Some(expected)
        );
    }
}

#[test]
fn direct_responses_observation_preserves_generic_typed_terminal_without_inventing_reason() {
    // The generic writer owns typed semantic-terminal state and must see the
    // original frame. Direct reason inference may only touch the diagnostic
    // snapshot, so a contradictory nonterminal mirror keeps the same typed
    // terminal as a plain generic observation while adding no finish reason.
    let payload = serde_json::json!({
        "type":"response.output_text.delta",
        "response":{"status":"completed"},
        "delta":"still streaming"
    });
    let generic = V3RuntimeStreamObservation::default();
    generic
        .record_provider_event_json(&payload)
        .expect("generic observation");
    let direct = V3RuntimeStreamObservation::default();
    direct
        .record_direct_responses_payload_observation(&payload)
        .expect("Direct observation");
    assert_eq!(
        direct.semantic_terminal().expect("Direct terminal state"),
        generic.semantic_terminal().expect("generic terminal state")
    );
    assert_eq!(
        direct.snapshot().expect("Direct snapshot").response_status,
        generic
            .snapshot()
            .expect("generic snapshot")
            .response_status
    );
    assert_eq!(
        direct.snapshot().expect("Direct snapshot").finish_reason,
        None
    );
}

#[test]
fn generic_provider_observation_keeps_completed_absence_without_direct_owner() {
    let observation = V3RuntimeStreamObservation::default();
    observation
        .record_provider_event_json(&serde_json::json!({
            "type": "response.completed",
            "response": {
                "status": "completed",
                "output": [{"type": "message", "content": [{"type": "output_text", "text": "ok"}]}]
            }
        }))
        .expect("generic observation");
    let snapshot = observation.snapshot().expect("observation snapshot");
    assert_eq!(snapshot.finish_reason, None);
}

#[test]
fn direct_responses_unsuccessful_or_unfinished_payloads_do_not_infer_success() {
    for payload in [
        serde_json::json!({"type":"response.incomplete","response":{"status":"incomplete"}}),
        serde_json::json!({"type":"response.failed","response":{"status":"failed"}}),
        serde_json::json!({"type":"response.completed","response":{"status":"incomplete"}}),
        serde_json::json!({"status":"in_progress","output":[]}),
    ] {
        let observation = V3RuntimeStreamObservation::default();
        observation
            .record_direct_responses_payload_observation(&payload)
            .expect("observation");
        assert_eq!(
            observation.snapshot().unwrap().finish_reason,
            None,
            "{payload}"
        );
    }
    for data in ["[DONE]", "{"] {
        let observation = V3RuntimeStreamObservation::default();
        let result = record_v3_provider_sse_json_frame(
            &[SseField::Named {
                name: "data".into(),
                value: data.into(),
            }],
            &observation,
        );
        if data == "{" {
            assert!(result.is_err());
        }
        assert_eq!(observation.snapshot().unwrap().finish_reason, None);
    }
    let eof_without_frame = V3RuntimeStreamObservation::default();
    assert_eq!(eof_without_frame.snapshot().unwrap().finish_reason, None);
}

#[test]
fn responses_event_name_does_not_supply_missing_json_type_before_precommit() {
    let fields = vec![
        SseField::Named {
            name: "event".to_owned(),
            value: "response.output_text.delta".to_owned(),
        },
        SseField::Named {
            name: "data".to_owned(),
            value: r#"{"delta":"recovered"}"#.to_owned(),
        },
    ];
    let data = normalize_v3_provider_sse_json_data_for_event_name(
        V3HubProviderWireProtocol::Responses,
        &fields,
    )
    .expect("transport event metadata must be ignored");
    assert_eq!(data, r#"{"delta":"recovered"}"#);
    let error = classify_v3_provider_sse_json_data(V3HubProviderWireProtocol::Responses, &data)
        .expect_err("missing provider JSON type must fail at the codec");
    assert!(
        error.contains("requires a non-empty type"),
        "unexpected error: {error}"
    );
}

#[test]
fn responses_transport_keepalive_event_is_consumed_before_semantic_classification() {
    let fields = vec![
        SseField::Named {
            name: "event".to_owned(),
            value: "keepalive".to_owned(),
        },
        SseField::Named {
            name: "data".to_owned(),
            value: r#"{"heartbeat":true}"#.to_owned(),
        },
    ];
    let data = normalize_v3_provider_sse_json_data_for_event_name(
        V3HubProviderWireProtocol::Responses,
        &fields,
    )
    .expect("registered transport keepalive must be consumed");
    assert!(data.is_empty());
    assert_eq!(
        classify_v3_provider_sse_json_data(V3HubProviderWireProtocol::Responses, &data)
            .expect("transport keepalive must not enter semantic classification"),
        None,
    );
}

#[test]
fn responses_json_keepalive_objects_are_transport_only() {
    for data in [
        r#"{"type":"keepalive"}"#,
        r#"{"type":"pong"}"#,
        r#"{"type":"heartbeat"}"#,
    ] {
        assert!(is_v3_provider_sse_transport_keepalive_frame(&[
            SseField::Named {
                name: "data".to_owned(),
                value: data.to_owned(),
            }
        ]));
        assert_eq!(
            classify_v3_provider_sse_json_data(V3HubProviderWireProtocol::Responses, data)
                .expect("transport keepalive must classify as buffered"),
            Some(V3ProviderResponsesJsonFrameOutcome::ContinueBuffering)
        );
    }
}

#[test]
fn responses_keepalive_event_name_is_transport_only_for_json_objects() {
    let fields = vec![
        SseField::Named {
            name: "event".to_owned(),
            value: "keepalive".to_owned(),
        },
        SseField::Named {
            name: "data".to_owned(),
            value: r#"{"heartbeat":true}"#.to_owned(),
        },
    ];
    assert!(is_v3_provider_sse_transport_keepalive_frame(&fields));
}

#[test]
fn unknown_transport_event_still_fails_responses_semantic_classification() {
    let fields = vec![
        SseField::Named {
            name: "event".to_owned(),
            value: "unknown".to_owned(),
        },
        SseField::Named {
            name: "data".to_owned(),
            value: r#"{"id":"resp_1"}"#.to_owned(),
        },
    ];
    let data = normalize_v3_provider_sse_json_data_for_event_name(
        V3HubProviderWireProtocol::Responses,
        &fields,
    )
    .expect("unknown event transport metadata remains observable");
    let error = classify_v3_provider_sse_json_data(V3HubProviderWireProtocol::Responses, &data)
        .expect_err("unknown event payload must remain fail-fast");
    assert!(
        error.contains("requires a non-empty type"),
        "unexpected error: {error}"
    );
}

#[test]
fn responses_payload_event_field_does_not_supply_missing_json_type() {
    let data = normalize_v3_provider_sse_json_data_with_event_name(
        V3HubProviderWireProtocol::Responses,
        r#"{"event":"response.output_text.delta","delta":"recovered"}"#,
        None,
    )
    .expect("JSON normalization must preserve the missing type");
    assert_eq!(
        data,
        r#"{"event":"response.output_text.delta","delta":"recovered"}"#
    );
    let error = classify_v3_provider_sse_json_data(V3HubProviderWireProtocol::Responses, &data)
        .expect_err("missing provider JSON type must fail at the codec");
    assert!(
        error.contains("requires a non-empty type"),
        "unexpected error: {error}"
    );
}

#[test]
fn responses_function_call_object_arguments_are_projected_as_json_string() {
    let data = normalize_v3_provider_sse_json_data_with_event_name(
            V3HubProviderWireProtocol::Responses,
            r#"{"type":"response.output_item.done","item":{"type":"function_call","call_id":"call_1","name":"exec_command","arguments":{"cmd":"pwd"}}}"#,
            None,
        )
        .expect("structured function arguments must be normalized");
    let value: Value = serde_json::from_str(&data).expect("normalized JSON");
    assert_eq!(value["item"]["arguments"], r#"{"cmd":"pwd"}"#);
    assert!(
        classify_v3_provider_sse_json_data(V3HubProviderWireProtocol::Responses, &data)
            .expect("normalized function_call must classify")
            .is_some()
    );
}

#[test]
fn value_normalization_matches_wire_normalization_for_structured_arguments() {
    let raw = r#"{"type":"response.output_item.done","item":{"type":"function_call","call_id":"call_1","name":"exec_command","arguments":{"cmd":"pwd"}}}"#;
    let expected: Value = serde_json::from_str(
        &normalize_v3_provider_sse_json_data_with_event_name(
            V3HubProviderWireProtocol::Responses,
            raw,
            None,
        )
        .expect("wire normalization"),
    )
    .expect("normalized JSON");
    let actual = normalize_v3_provider_sse_json_value_with_event_name(
        V3HubProviderWireProtocol::Responses,
        serde_json::from_str(raw).expect("input JSON"),
        None,
    )
    .expect("value normalization");
    assert_eq!(actual, expected);
    assert_eq!(actual["item"]["arguments"], r#"{"cmd":"pwd"}"#);

    let chat = serde_json::json!({"type":"message","id":"same"});
    assert_eq!(
        normalize_v3_provider_sse_json_value_with_event_name(
            V3HubProviderWireProtocol::OpenAiChat,
            chat.clone(),
            None,
        )
        .expect("non-Responses unchanged"),
        chat
    );
}

#[test]
fn responses_classifier_normalizes_raw_structured_function_call_arguments() {
    let data = r#"{"type":"response.completed","response":{"id":"resp_1","output":[{"type":"function_call","call_id":"call_1","name":"exec_command","arguments":{"cmd":"pwd"}}]}}"#;
    assert_eq!(
        classify_v3_provider_sse_json_data(V3HubProviderWireProtocol::Responses, data)
            .expect("raw structured function_call arguments must be accepted at codec owner"),
        Some(V3ProviderResponsesJsonFrameOutcome::Terminal)
    );
}

#[test]
fn responses_partial_function_call_preserves_missing_and_null_arguments() {
    for arguments in ["missing", "null"] {
        let item = if arguments == "missing" {
            r#"{"type":"function_call","call_id":"call_1","name":"exec_command"}"#
        } else {
            r#"{"type":"function_call","call_id":"call_1","name":"exec_command","arguments":null}"#
        };
        let data = format!(r#"{{"type":"response.output_item.added","item":{item}}}"#);
        let normalized = normalize_v3_provider_sse_json_data_with_event_name(
            V3HubProviderWireProtocol::Responses,
            &data,
            None,
        )
        .expect("partial function call must normalize");
        let value: Value = serde_json::from_str(&normalized).expect("normalized JSON");
        if arguments == "missing" {
            assert!(value["item"].get("arguments").is_none());
        } else {
            assert_eq!(value["item"]["arguments"], "null");
        }
        assert_eq!(
            classify_v3_provider_sse_json_data(V3HubProviderWireProtocol::Responses, &normalized)
                .expect("partial function call must classify")
                .expect("classified outcome"),
            V3ProviderResponsesJsonFrameOutcome::StartClientStream
        );
    }
}

#[test]
fn responses_function_call_scalar_arguments_are_projected_as_json_string() {
    for (raw, expected) in [("7", "7"), ("true", "true"), ("null", "null")] {
        let data = format!(
            r#"{{"type":"response.output_item.done","item":{{"type":"function_call","call_id":"call_1","name":"exec_command","arguments":{raw}}}}}"#
        );
        let normalized = normalize_v3_provider_sse_json_data_with_event_name(
            V3HubProviderWireProtocol::Responses,
            &data,
            None,
        )
        .expect("scalar function arguments must be normalized");
        let value: Value = serde_json::from_str(&normalized).expect("normalized JSON");
        assert_eq!(value["item"]["arguments"], expected);
        assert!(classify_v3_provider_sse_json_data(
            V3HubProviderWireProtocol::Responses,
            &normalized
        )
        .expect("normalized scalar function_call must classify")
        .is_some());
    }
}

#[test]
fn responses_terminal_function_call_missing_arguments_is_preserved() {
    let data = normalize_v3_provider_sse_json_data_with_event_name(
            V3HubProviderWireProtocol::Responses,
            r#"{"type":"response.output_item.done","item":{"type":"function_call","call_id":"call_1","name":"exec_command"}}"#,
            None,
        )
        .expect("terminal frame normalization must not guess arguments");
    let event: Value = serde_json::from_str(&data).unwrap();
    assert!(event["item"].get("arguments").is_none());
    assert!(
        classify_v3_provider_sse_json_data(V3HubProviderWireProtocol::Responses, &data).is_ok()
    );
}

#[test]
fn responses_function_call_normalization_ignores_metadata_shadow_objects() {
    let data = normalize_v3_provider_sse_json_data_with_event_name(
            V3HubProviderWireProtocol::Responses,
            r#"{"type":"response.completed","response":{"output":[{"type":"function_call","call_id":"call_1","name":"exec_command","arguments":{"cmd":"pwd"}}],"metadata":{"shadow":{"type":"function_call","arguments":{"keep":"object"}}}}}"#,
            None,
        )
        .expect("registered output item must normalize without walking metadata");
    let value: Value = serde_json::from_str(&data).expect("normalized JSON");
    assert_eq!(
        value["response"]["output"][0]["arguments"],
        r#"{"cmd":"pwd"}"#
    );
    assert_eq!(
        value["response"]["metadata"]["shadow"]["arguments"],
        serde_json::json!({"keep":"object"})
    );
}

#[test]
fn garbage_without_any_complete_json_still_fails_fast() {
    // 没有完整 JSON 的纯垃圾（含控制字符）不得被吞掉：整体兼容只容忍
    // "完整 JSON + 尾随噪声"，纯噪声仍 fail-fast。
    let error = parse_v3_provider_sse_json_data("\u{1}not json at all")
        .expect_err("garbage without any JSON must still fail");
    assert!(error.contains("malformed"));
    let error = parse_v3_provider_sse_json_data("{\"a\":1")
        .expect_err("unterminated JSON without a complete value must still fail");
    assert!(error.contains("malformed"));
}

#[test]
fn escaped_sequences_are_not_double_escaped() {
    // 已转义的 \\n 文本（反斜杠+n，无控制字节）不得被再次转义。
    let data = r#"{"type":"response.output_text.delta","delta":"a\\nb"}"#;
    let value =
        parse_v3_provider_sse_json_data(data).expect("escaped sequences must parse untouched");
    assert_eq!(value.unwrap()["delta"], "a\\nb");
}

#[test]
fn trailing_data_after_complete_json_is_not_silently_discarded() {
    // 一帧 data 的完整语义必须整体判定。首行完整 JSON 后的第二行不能被
    // 当作“噪声”丢掉，否则 client 看不到的事件会被错误地当成成功。
    let data =
        "{\"type\":\"response.completed\",\"response\":{\"status\":\"completed\"}}\n\ngarbage tail";
    let error = parse_v3_provider_sse_json_data(data)
        .expect_err("trailing data must remain a retryable malformed-frame error");
    assert!(error.contains("malformed"), "unexpected error: {error}");
}

#[test]
fn multiple_json_objects_are_not_reduced_to_the_first_event() {
    // 不能选择第一个对象并忽略第二个对象；现有单值接口必须显式拒绝，
    // 由 Direct 的未提交尝试重试，而不是伪造一个不完整的成功流。
    let data = "{\"type\":\"response.completed\"}\n{\"type\":\"response.created\"}";
    let error = parse_v3_provider_sse_json_data(data)
        .expect_err("a multi-object frame cannot drop its second event");
    assert!(error.contains("malformed"), "unexpected error: {error}");
}

#[test]
fn trailing_garbage_with_control_characters_remains_unrecoverable() {
    // 字符串内控制字符可规范化，但结构性尾随残片没有无损解释，不能借
    // “兼容”丢掉残片。
    let data = "{\"type\":\"response.output_text.delta\",\"delta\":\"line\u{1}two\"}\ntail";
    let error = parse_v3_provider_sse_json_data(data)
        .expect_err("tail must remain visible as a malformed frame");
    assert!(error.contains("malformed"), "unexpected error: {error}");
}
