use super::*;
use futures_util::stream;
use serde_json::json;

#[tokio::test]
async fn gemini_terminal_buffered_and_json_outcomes_match_despite_nonterminal_tail() {
    use crate::hub_v1::gemini_responses_codec::project_gemini_response;
    for (reason, incomplete) in [
        ("SAFETY", Some("content_filter")),
        ("MAX_TOKENS", Some("max_output_tokens")),
        ("FUTURE_TERMINAL", None),
    ] {
        for reverse in [false, true] {
            let original = json!({"index":7,"finishReason":reason,"finishMessage":"original terminal","opaque":{"nested":[true,17]},"content":{"role":"model","opaque_content":{"original":true},"parts":[{"text":"seven"}]}});
            let stop =
                json!({"index":3,"finishReason":"STOP","content":{"parts":[{"text":"three"}]}});
            let candidates = if reverse {
                vec![stop, original.clone()]
            } else {
                vec![original.clone(), stop]
            };
            let expected =
                project_gemini_response(&json!({"candidates":candidates}), "parity").unwrap();
            for tail in ["", "FINISH_REASON_UNSPECIFIED"] {
                let frames = candidates
                    .iter()
                    .map(
                        |c| Ok(format!("data: {}\n\n", json!({"candidates":[c]})).into_bytes().into()),
                    )
                    .chain([Ok(format!(
                        "data: {}\n\n",
                        json!({"candidates":[{"index":7,"finishReason":tail,"content":{"parts":[]}}]})
                    )
                    .into_bytes().into())])
                    .collect::<Vec<_>>();
                let buffered = materialize_gemini_provider_events(
                    Box::pin(stream::iter(frames)),
                    &V3RuntimeStreamObservation::default(),
                )
                .await
                .unwrap();
                let response = project_gemini_response(&buffered, "parity").unwrap();
                assert_eq!(response, expected);
                assert_eq!(
                    response["status"],
                    if incomplete.is_some() {
                        "incomplete"
                    } else {
                        "completed"
                    }
                );
                if let Some(incomplete) = incomplete {
                    assert_eq!(response["incomplete_details"]["reason"], incomplete);
                }
                let row = response["gemini_candidate_outcomes"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|r| r["candidate_index"] == 7)
                    .unwrap();
                assert_eq!(row["finishReason"], original["finishReason"]);
                assert_eq!(row["finishMessage"], original["finishMessage"]);
                assert_eq!(row["opaque"], original["opaque"]);
                assert_eq!(row["content"]["role"], "model");
                assert_eq!(
                    row["content"]["opaque_content"],
                    original["content"]["opaque_content"]
                );
            }
        }
    }
}

#[tokio::test]
async fn gemini_terminal_unfinished_candidate_cannot_be_completed_by_defaults_or_feedback() {
    for reason in [None, Some(""), Some("FINISH_REASON_UNSPECIFIED")] {
        for feedback in ["", "BLOCK_REASON_UNSPECIFIED", "SAFETY"] {
            let mut candidate = json!({"index":0,"content":{"parts":[{"text":"unfinished"}]}});
            if let Some(reason) = reason {
                candidate["finishReason"] = json!(reason);
            }
            let provider = Box::pin(stream::iter(vec![
                Ok(format!("data: {}\n\n", json!({"candidates":[candidate]}))
                    .into_bytes()
                    .into()),
                Ok(format!(
                    "data: {}\n\n",
                    json!({"promptFeedback":{"blockReason":feedback}})
                )
                .into_bytes()
                .into()),
            ]));
            let result = materialize_gemini_provider_events(
                provider,
                &V3RuntimeStreamObservation::default(),
            )
            .await;
            assert!(
                matches!(
                    result,
                    Err(V3ResponsesRelayRuntimeError::ProviderResponseEventCodec(_))
                ),
                "reason={reason:?} feedback={feedback}: {result:?}"
            );
        }
    }
}

#[tokio::test]
async fn gemini_materialization_buffers_complete_attempt_and_requires_terminal() {
    let first = serde_json::json!({"candidates":[{"index":0,"content":{"parts":[{"text":"before tool"}]}}]});
    let final_frame = serde_json::json!({"candidates":[{"index":0,"content":{"parts":[{"functionCall":{"name":"declared_name","args":{"input":"complete input","extra":[1,2,3]}}}]},"finishReason":"STOP"}],"usageMetadata":{"totalTokenCount":5}});
    let provider = Box::pin(stream::iter(vec![
        Ok(format!("data: {first}\n\n").into_bytes().into()),
        Ok(format!("data: {final_frame}\n\n").into_bytes().into()),
    ]));
    let response = materialize_v3_provider_sse_as_canonical_response(
        V3HubProviderWireProtocol::Gemini,
        provider,
    )
    .await
    .unwrap();
    assert_eq!(
        response["candidates"][0]["content"]["parts"][0]["text"],
        "before tool"
    );
    assert_eq!(
        response["candidates"][0]["content"]["parts"][1]["functionCall"]["args"]["extra"],
        serde_json::json!([1, 2, 3])
    );
    assert_eq!(response["usageMetadata"]["totalTokenCount"], 5);
    let provider = Box::pin(stream::iter(vec![Ok(format!("data: {first}\n\n")
        .into_bytes()
        .into())]));
    assert!(
        matches!(materialize_v3_provider_sse_as_canonical_response(V3HubProviderWireProtocol::Gemini, provider).await,
        Err(V3ResponsesRelayRuntimeError::ProviderResponseEventCodec(message)) if message.contains("without terminal"))
    );
}

#[tokio::test]
async fn gemini_materialization_preserves_later_candidate_after_first_terminal() {
    let first = serde_json::json!({"candidates":[{"index":0,"content":{"role":"model","parts":[{"text":"candidate zero"}]},"finishReason":"STOP"}]});
    let second = serde_json::json!({"candidates":[{"index":1,"content":{"role":"model","parts":[{"functionCall":{"name":"declared_name","args":{"left":17,"right":25}}}]}}]});
    let third = serde_json::json!({"candidates":[{"index":1,"finishReason":"STOP"}],"usageMetadata":{"totalTokenCount":5}});
    let provider = Box::pin(stream::iter(vec![
        Ok(format!("data: {first}\n\n").into_bytes().into()),
        Ok(format!("data: {second}\n\n").into_bytes().into()),
        Ok(format!("data: {third}\n\n").into_bytes().into()),
    ]));
    let response = materialize_v3_provider_sse_as_canonical_response(
        V3HubProviderWireProtocol::Gemini,
        provider,
    )
    .await
    .expect("complete buffering must keep reading after the first candidate terminal");
    assert_eq!(
        response["candidates"][0]["content"]["parts"][0]["text"],
        "candidate zero"
    );
    assert_eq!(
        response["candidates"][1]["content"]["parts"][0]["functionCall"]["name"],
        "declared_name"
    );
    assert_eq!(response["usageMetadata"]["totalTokenCount"], 5);
}

#[tokio::test]
async fn gemini_materialization_propagates_late_error_after_first_terminal() {
    let first = serde_json::json!({"candidates":[{"index":0,"content":{"role":"model","parts":[{"text":"committed candidate zero"}]},"finishReason":"STOP"}]});
    let late = serde_json::json!({"error":{"code":"late_provider_error","message":"typed late provider error"}});
    let provider = Box::pin(stream::iter(vec![
        Ok(format!("data: {first}\n\n").into_bytes().into()),
        Ok(format!("data: {late}\n\n").into_bytes().into()),
    ]));
    let error = materialize_v3_provider_sse_as_canonical_response(
        V3HubProviderWireProtocol::Gemini,
        provider,
    )
    .await
    .expect_err("a typed late provider error must not become a committed success");
    assert!(matches!(
        error,
        V3ResponsesRelayRuntimeError::ProviderResponseSemanticFailure { ref code, .. }
            if code == "late_provider_error"
    ));
}

#[tokio::test]
async fn gemini_materialization_propagates_late_transport_error_after_first_terminal() {
    let first = serde_json::json!({"candidates":[{"index":0,"content":{"role":"model","parts":[{"text":"committed candidate zero"}]},"finishReason":"STOP"}]});
    let provider = Box::pin(stream::iter(vec![
        Ok(format!("data: {first}\n\n").into_bytes().into()),
        Err(
            routecodex_v3_provider_responses::V3ProviderError::ResponseBody {
                request_id: "req-gemini-late-transport".to_owned(),
                provider_id: "provider-gemini-late-transport".to_owned(),
                reason: "provider read failed after terminal".to_owned(),
            },
        ),
    ]));
    let error = materialize_v3_provider_sse_as_canonical_response(
        V3HubProviderWireProtocol::Gemini,
        provider,
    )
    .await
    .expect_err("a late provider transport error must not become a committed success");
    assert!(matches!(error, V3ResponsesRelayRuntimeError::Provider(_)));
}

#[tokio::test]
async fn gemini_materialization_accepts_prompt_block_without_candidates() {
    let blocked = serde_json::json!({"promptFeedback":{"blockReason":"SAFETY"}});
    let provider = Box::pin(stream::iter(vec![Ok(format!("data: {blocked}\n\n")
        .into_bytes()
        .into())]));
    let response = materialize_v3_provider_sse_as_canonical_response(
        V3HubProviderWireProtocol::Gemini,
        provider,
    )
    .await
    .expect("a documented prompt-block terminal is a legal business response");
    assert_eq!(response["promptFeedback"]["blockReason"], "SAFETY");
    assert!(
        response.get("candidates").is_none()
            || response["candidates"]
                .as_array()
                .is_some_and(|candidates| candidates.is_empty())
    );
}

#[tokio::test]
async fn gemini_materialization_retains_single_candidate_filter_terminal() {
    let filtered = serde_json::json!({"candidates":[{"index":0,"finishReason":"SAFETY"}],"usageMetadata":{"totalTokenCount":5}});
    let provider = Box::pin(stream::iter(vec![Ok(format!("data: {filtered}\n\n")
        .into_bytes()
        .into())]));
    let response = materialize_v3_provider_sse_as_canonical_response(
        V3HubProviderWireProtocol::Gemini,
        provider,
    )
    .await
    .expect("a provider content-filter terminal is a legal business response");
    assert_eq!(response["candidates"][0]["finishReason"], "SAFETY");
    assert_eq!(response["usageMetadata"]["totalTokenCount"], 5);
}

struct RewriteChatMaterializationHook {
    notifications: usize,
}

impl V3OpenAiChatSseSemanticHook for RewriteChatMaterializationHook {
    fn notify(&mut self, _input: &V3OpenAiChatSseHookInput<'_>) -> Result<(), String> {
        self.notifications += 1;
        Ok(())
    }

    fn rewrite(
        &mut self,
        semantic: &mut V3OpenAiChatSseSemanticObject,
    ) -> Result<(), V3OpenAiChatSseTreeError> {
        for choice in &mut semantic.choices {
            if let V3OpenAiChatSseDelta::Text(text) = &mut choice.delta {
                *text = "rewritten by relay hook".to_owned();
            }
        }
        Ok(())
    }
}

#[test]
fn ping_tail_frame_after_done_is_recognized() {
    assert!(is_v3_openai_chat_ping_tail_frame(
        r#"{"type":"ping","cost":"0"}"#
    ));
    assert!(is_v3_openai_chat_ping_tail_frame(r#"{"type":"ping"}"#));
    // Chat-style gateways settle cost with an empty-choices frame after [DONE].
    assert!(is_v3_openai_chat_ping_tail_frame(
        r#"{"choices":[],"cost":"0"}"#
    ));
    assert!(is_v3_openai_chat_ping_tail_frame(r#"{"choices":[]}"#));
}

#[test]
fn semantic_frames_after_done_are_not_ping() {
    assert!(!is_v3_openai_chat_ping_tail_frame(
        r#"{"type":"response.completed","response":{"status":"completed"}}"#
    ));
    assert!(!is_v3_openai_chat_ping_tail_frame(
        r#"{"id":"x","choices":[{}]}"#
    ));
    assert!(!is_v3_openai_chat_ping_tail_frame(
        r#"{"choices":[{"index":0,"delta":{"content":"hi"}}]}"#
    ));
    assert!(!is_v3_openai_chat_ping_tail_frame("not json"));
    assert!(!is_v3_openai_chat_ping_tail_frame("[1,2,3]"));
}

#[tokio::test]
async fn chat_materialization_applies_injected_typed_hook_before_reducer() {
    let observation = V3RuntimeStreamObservation::default();
    let provider = Box::pin(stream::iter(vec![Ok(
        concat!(
            "data: {\"id\":\"chatcmpl_hook\",\"object\":\"chat.completion.chunk\",\"created\":7,\"model\":\"chat-model\",\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":\"original\"},\"finish_reason\":null}]}\n\n",
            "data: {\"id\":\"chatcmpl_hook\",\"object\":\"chat.completion.chunk\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
            "data: {\"id\":\"chatcmpl_hook\",\"object\":\"chat.completion.chunk\",\"choices\":[],\"usage\":{\"prompt_tokens\":1,\"completion_tokens\":1,\"total_tokens\":2}}\n\n",
            "data: [DONE]\n\n",
        )
        .as_bytes()
        .to_vec().into(),
    )]));
    let mut hook = RewriteChatMaterializationHook { notifications: 0 };

    let output = build_v3_hub_resp_inbound_02_from_openai_chat_provider_stream_events_with_hook(
        provider,
        &observation,
        &mut hook,
    )
    .await
    .expect("typed Chat hook should materialize successfully");

    assert_eq!(hook.notifications, 3);
    assert_eq!(
        output["choices"][0]["message"]["content"],
        "rewritten by relay hook"
    );
    assert_eq!(output["choices"][0]["finish_reason"], "stop");
}

#[tokio::test]
async fn chat_materialization_stops_at_non_usage_frame_after_terminal() {
    let observation = V3RuntimeStreamObservation::default();
    let provider = Box::pin(stream::iter(vec![Ok(
        concat!(
            "data: {\"id\":\"chatcmpl_stop\",\"object\":\"chat.completion.chunk\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"ok\"},\"finish_reason\":null}]}\n\n",
            "data: {\"id\":\"chatcmpl_stop\",\"object\":\"chat.completion.chunk\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
            "data: {\"id\":\"chatcmpl_stop\",\"object\":\"chat.completion.chunk\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"late\"},\"finish_reason\":null}]}\n\n",
        )
        .as_bytes()
        .to_vec().into(),
    )]));
    let mut hook = RewriteChatMaterializationHook { notifications: 0 };

    let output = build_v3_hub_resp_inbound_02_from_openai_chat_provider_stream_events_with_hook(
        provider,
        &observation,
        &mut hook,
    )
    .await
    .expect("terminal frame must close the materialized response");

    assert_eq!(
        output["choices"][0]["message"]["content"],
        "rewritten by relay hook"
    );
    assert_eq!(hook.notifications, 2);
}

#[tokio::test]
async fn clean_eof_without_finish_reason_is_stop_without_tool_call() {
    let observation = V3RuntimeStreamObservation::default();
    let provider = Box::pin(stream::iter(vec![Ok(
        b"data: {\"id\":\"chatcmpl_eof\",\"object\":\"chat.completion.chunk\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"ok\"},\"finish_reason\":null}]}\n\n".to_vec().into(),
    )]));

    let error = build_v3_hub_resp_inbound_02_from_openai_chat_provider_stream_events(
        provider,
        &observation,
    )
    .await
    .expect_err("clean EOF without a semantic terminal must fail");

    assert!(matches!(
        error,
        V3ResponsesRelayRuntimeError::ProviderResponseEventCodec(message)
            if message.contains("EOF") || message.contains("terminal")
    ));
}

#[tokio::test]
async fn done_without_finish_reason_is_not_a_semantic_terminal() {
    let observation = V3RuntimeStreamObservation::default();
    let provider = Box::pin(stream::iter(vec![Ok(
        b"data: {\"id\":\"chatcmpl_done\",\"object\":\"chat.completion.chunk\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"ok\"},\"finish_reason\":null}]}\n\ndata: [DONE]\n\n".to_vec().into(),
    )]));

    let error = build_v3_hub_resp_inbound_02_from_openai_chat_provider_stream_events(
        provider,
        &observation,
    )
    .await
    .expect_err("[DONE] without a semantic terminal must fail");

    assert!(matches!(
        error,
        V3ResponsesRelayRuntimeError::ProviderResponseEventCodec(message)
            if message.contains("EOF") && message.contains("terminal")
    ));
}

#[tokio::test]
async fn empty_chat_sse_reason_waits_for_real_terminal() {
    let observation = V3RuntimeStreamObservation::default();
    let provider = Box::pin(stream::iter(vec![Ok(concat!(
        "data: {\"id\":\"chatcmpl_empty\",\"object\":\"chat.completion.chunk\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"ok\"},\"finish_reason\":\"\"}]}\n\n",
        "data: {\"id\":\"chatcmpl_empty\",\"object\":\"chat.completion.chunk\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
        "data: [DONE]\n\n",
    ).as_bytes().to_vec().into())]));
    let response = build_v3_hub_resp_inbound_02_from_openai_chat_provider_stream_events(
        provider,
        &observation,
    )
    .await
    .expect("empty intermediate reason must not reject the complete SSE stream");
    assert_eq!(response["choices"][0]["message"]["content"], "ok");
    assert_eq!(response["choices"][0]["finish_reason"], "stop");
}

#[tokio::test]
async fn blank_chat_sse_reason_waits_for_real_terminal() {
    let observation = V3RuntimeStreamObservation::default();
    let provider = Box::pin(stream::iter(vec![Ok(concat!(
        "data: {\"id\":\"chatcmpl_blank\",\"object\":\"chat.completion.chunk\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"ok\"},\"finish_reason\":\"  \"}]}\n\n",
        "data: {\"id\":\"chatcmpl_blank\",\"object\":\"chat.completion.chunk\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
        "data: [DONE]\n\n",
    ).as_bytes().to_vec().into())]));
    let response = build_v3_hub_resp_inbound_02_from_openai_chat_provider_stream_events(
        provider,
        &observation,
    )
    .await
    .expect("blank intermediate reason must not reject the complete SSE stream");
    assert_eq!(response["choices"][0]["message"]["content"], "ok");
    assert_eq!(response["choices"][0]["finish_reason"], "stop");
}

#[tokio::test]
async fn blank_chat_sse_reason_without_terminal_fails_as_incomplete_stream() {
    let observation = V3RuntimeStreamObservation::default();
    let provider = Box::pin(stream::iter(vec![Ok(b"data: {\"id\":\"chatcmpl_blank\",\"object\":\"chat.completion.chunk\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"ok\"},\"finish_reason\":\"  \"}]}\n\ndata: [DONE]\n\n".to_vec().into())]));
    let error = build_v3_hub_resp_inbound_02_from_openai_chat_provider_stream_events(
        provider,
        &observation,
    )
    .await
    .expect_err("blank reason and transport closeout cannot authorize success");
    assert!(
        matches!(error, V3ResponsesRelayRuntimeError::ProviderResponseEventCodec(message)
        if message.contains("EOF") && message.contains("terminal"))
    );
}

#[tokio::test]
async fn empty_chat_sse_reason_without_terminal_fails_as_incomplete_stream() {
    let observation = V3RuntimeStreamObservation::default();
    let provider = Box::pin(stream::iter(vec![Ok(b"data: {\"id\":\"chatcmpl_empty\",\"object\":\"chat.completion.chunk\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"ok\"},\"finish_reason\":\"\"}]}\n\ndata: [DONE]\n\n".to_vec().into())]));
    let error = build_v3_hub_resp_inbound_02_from_openai_chat_provider_stream_events(
        provider,
        &observation,
    )
    .await
    .expect_err("empty reason and transport closeout cannot authorize success");
    assert!(
        matches!(error, V3ResponsesRelayRuntimeError::ProviderResponseEventCodec(message)
        if message.contains("EOF") && message.contains("terminal"))
    );
}

#[tokio::test]
async fn nonstring_chat_sse_reason_fails_before_later_terminal() {
    let observation = V3RuntimeStreamObservation::default();
    let provider = Box::pin(stream::iter(vec![Ok(concat!(
        "data: {\"id\":\"chatcmpl_invalid\",\"object\":\"chat.completion.chunk\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"ok\"},\"finish_reason\":7}]}\n\n",
        "data: {\"id\":\"chatcmpl_invalid\",\"object\":\"chat.completion.chunk\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
    ).as_bytes().to_vec().into())]));
    let error = build_v3_hub_resp_inbound_02_from_openai_chat_provider_stream_events(
        provider,
        &observation,
    )
    .await
    .expect_err("malformed reason cannot be repaired by a later terminal");
    assert!(
        matches!(error, V3ResponsesRelayRuntimeError::ProviderResponseEventCodec(message)
        if message.contains("finish reason") && message.contains("string"))
    );
}

#[tokio::test]
async fn done_without_content_still_fails_closed() {
    let observation = V3RuntimeStreamObservation::default();
    let provider = Box::pin(stream::iter(vec![Ok(b"data: [DONE]\n\n".to_vec().into())]));

    let error = build_v3_hub_resp_inbound_02_from_openai_chat_provider_stream_events(
        provider,
        &observation,
    )
    .await
    .expect_err("[DONE] without a semantic response must not become success");

    assert!(matches!(
        error,
        V3ResponsesRelayRuntimeError::ProviderResponseEventCodec(message)
            if message.contains("EOF") && message.contains("terminal")
    ));
}

#[tokio::test]
async fn clean_eof_with_complete_tool_call_is_not_a_semantic_terminal() {
    let observation = V3RuntimeStreamObservation::default();
    let provider = Box::pin(stream::iter(vec![Ok(
        b"data: {\"id\":\"chatcmpl_tool_eof\",\"object\":\"chat.completion.chunk\",\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_1\",\"type\":\"function\",\"function\":{\"name\":\"lookup\",\"arguments\":\"{}\"}}]},\"finish_reason\":null}]}\n\n".to_vec().into(),
    )]));

    let error = build_v3_hub_resp_inbound_02_from_openai_chat_provider_stream_events(
        provider,
        &observation,
    )
    .await
    .expect_err("tool call without a semantic terminal must fail");

    assert!(matches!(
        error,
        V3ResponsesRelayRuntimeError::ProviderResponseEventCodec(message)
            if message.contains("EOF") && message.contains("terminal")
    ));
}

#[tokio::test]
async fn provider_network_error_is_reported_as_provider_network_error() {
    let observation = V3RuntimeStreamObservation::default();
    let provider = Box::pin(stream::iter(vec![Ok(
        b"data: {\"id\":\"chatcmpl_network_error\",\"created\":7,\"model\":\"chat-model\",\"choices\":[{\"index\":0,\"finish_reason\":\"network_error\",\"delta\":{\"role\":\"assistant\",\"content\":\"\"}}]}\n\n".to_vec().into(),
    )]));

    let error = build_v3_hub_resp_inbound_02_from_openai_chat_provider_stream_events(
        provider,
        &observation,
    )
    .await
    .expect_err("provider network_error must not become a successful completion");

    assert!(matches!(
        error,
        V3ResponsesRelayRuntimeError::ProviderResponseSemanticFailure {
            status: 502,
            ref code,
            ref message,
        } if code == "network_error"
            && message.contains("finish_reason=network_error")
    ));
}

#[tokio::test]
async fn provider_length_finish_reason_materializes_partial_success() {
    let observation = V3RuntimeStreamObservation::default();
    let provider = Box::pin(stream::iter(vec![Ok(
        b"data: {\"id\":\"chatcmpl_length\",\"object\":\"chat.completion.chunk\",\"created\":7,\"model\":\"chat-model\",\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":\"partial\"},\"finish_reason\":null}]}\n\ndata: {\"id\":\"chatcmpl_length\",\"object\":\"chat.completion.chunk\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"length\"}]}\n\n".to_vec().into(),
    )]));

    let response = build_v3_hub_resp_inbound_02_from_openai_chat_provider_stream_events(
        provider,
        &observation,
    )
    .await
    .expect("a provider length terminal is a valid partial completion");

    assert_eq!(response["choices"][0]["message"]["content"], "partial");
    assert_eq!(response["choices"][0]["finish_reason"], "length");
}

#[tokio::test]
async fn provider_max_token_aliases_materialize_partial_success() {
    let observation = V3RuntimeStreamObservation::default();
    for finish_reason in ["max_tokens", "max_output_tokens"] {
        let provider = Box::pin(stream::iter(vec![Ok(
            format!(
                "data: {{\"id\":\"chatcmpl_max_tokens\",\"object\":\"chat.completion.chunk\",\"created\":7,\"model\":\"chat-model\",\"choices\":[{{\"index\":0,\"delta\":{{\"role\":\"assistant\",\"content\":\"partial\"}},\"finish_reason\":\"{finish_reason}\"}}]}}\n\n"
            )
            .into_bytes()
            .into(),
        )]));

        let response = build_v3_hub_resp_inbound_02_from_openai_chat_provider_stream_events(
            provider,
            &observation,
        )
        .await
        .expect("a provider max token alias terminal is a valid partial completion");

        assert_eq!(response["choices"][0]["message"]["content"], "partial");
        assert_eq!(response["choices"][0]["finish_reason"], "length");
    }
}

#[tokio::test]
async fn provider_content_filter_finish_reason_survives_materialization() {
    let observation = V3RuntimeStreamObservation::default();
    let provider = Box::pin(stream::iter(vec![Ok(
        b"data: {\"id\":\"chatcmpl_filter\",\"object\":\"chat.completion.chunk\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"content_filter\"}]}\n\n".to_vec().into(),
    )]));

    let response = build_v3_hub_resp_inbound_02_from_openai_chat_provider_stream_events(
        provider,
        &observation,
    )
    .await
    .expect("content_filter is a representable provider terminal");
    assert_eq!(response["choices"][0]["finish_reason"], "content_filter");
    assert_eq!(response["choices"][0]["message"]["content"], "");
}

#[tokio::test]
async fn responses_terminal_is_not_reopened_by_late_provider_read_error() {
    let observation = V3RuntimeStreamObservation::default();
    let provider = Box::pin(stream::iter(vec![
        Ok(b"data: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_late_error\",\"status\":\"completed\",\"output\":[{\"type\":\"message\",\"content\":[{\"type\":\"output_text\",\"text\":\"done\"}]}]}}\n\n".to_vec().into()),
        Err(routecodex_v3_provider_responses::V3ProviderError::ResponseBody {
            request_id: "req-late-error".to_owned(),
            provider_id: "provider-late-error".to_owned(),
            reason: "provider read failed after terminal".to_owned(),
        }),
    ]));

    let response =
        build_v3_hub_resp_inbound_02_from_responses_provider_stream_events(provider, &observation)
            .await
            .expect("a late provider read error cannot reopen a confirmed Responses terminal");

    assert_eq!(response["status"], "completed");
    assert_eq!(response["output"][0]["content"][0]["text"], "done");
}

#[tokio::test]
async fn anthropic_terminal_is_not_reopened_by_late_provider_read_error() {
    let observation = V3RuntimeStreamObservation::default();
    let provider = Box::pin(stream::iter(vec![
        Ok(b"event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_late_error\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"claude\",\"content\":[]}}\n\nevent: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\nevent: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"done\"}}\n\nevent: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"}}\n\nevent: message_stop\ndata: {\"type\":\"message_stop\"}\n\n".to_vec().into()),
        Err(routecodex_v3_provider_responses::V3ProviderError::ResponseBody {
            request_id: "req-anthropic-late-error".to_owned(),
            provider_id: "provider-anthropic-late-error".to_owned(),
            reason: "provider read failed after message_stop".to_owned(),
        }),
    ]));

    // Non-empty content must still pass the complete-attempt acceptance
    // judgment, and a late read error must not reopen the terminal.
    let response =
        build_v3_hub_resp_inbound_02_from_provider_stream_events_for_protocol_with_context(
            V3HubProviderWireProtocol::Anthropic,
            provider,
            &observation,
            &V3AnthropicResponsesProjectionContext::default(),
        )
        .await
        .expect("a late provider read error cannot reopen a confirmed Anthropic terminal");

    assert_eq!(response["status"], "completed");
    assert_eq!(response["output"][0]["content"][0]["text"], "done");
}

#[tokio::test]
async fn anthropic_empty_complete_terminal_is_internal_502() {
    let observation = V3RuntimeStreamObservation::default();
    let provider = Box::pin(stream::iter(vec![Ok(
        b"event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_empty_terminal\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"claude\",\"content\":[]}}\n\nevent: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"}}\n\nevent: message_stop\ndata: {\"type\":\"message_stop\"}\n\n".to_vec().into(),
    )]));

    // The empty-attempt judgment is owned by the complete-attempt success
    // acceptance dispatcher, so drive it through that entry point.
    let error = build_v3_hub_resp_inbound_02_from_provider_stream_events_for_protocol_with_context(
        V3HubProviderWireProtocol::Anthropic,
        provider,
        &observation,
        &V3AnthropicResponsesProjectionContext::default(),
    )
    .await
    .expect_err("an empty complete Anthropic attempt must become an internal 502");

    assert!(matches!(
        error,
        V3ResponsesRelayRuntimeError::ProviderResponseSemanticFailure {
            status: 502,
            ref code,
            ..
        } if code == "provider_response_empty"
    ));
}

#[tokio::test]
async fn chat_terminal_is_not_reopened_by_late_provider_read_error() {
    let observation = V3RuntimeStreamObservation::default();
    let provider = Box::pin(stream::iter(vec![
        Ok(b"data: {\"id\":\"chatcmpl_late_error\",\"object\":\"chat.completion.chunk\",\"created\":7,\"model\":\"chat-model\",\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":\"done\"},\"finish_reason\":null}]}\n\ndata: {\"id\":\"chatcmpl_late_error\",\"object\":\"chat.completion.chunk\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n".to_vec().into()),
        Err(routecodex_v3_provider_responses::V3ProviderError::ResponseBody {
            request_id: "req-chat-late-error".to_owned(),
            provider_id: "provider-chat-late-error".to_owned(),
            reason: "provider read failed after finish_reason".to_owned(),
        }),
    ]));

    let response = build_v3_hub_resp_inbound_02_from_openai_chat_provider_stream_events(
        provider,
        &observation,
    )
    .await
    .expect("a late provider read error cannot reopen a confirmed Chat terminal");

    assert_eq!(response["choices"][0]["finish_reason"], "stop");
}
