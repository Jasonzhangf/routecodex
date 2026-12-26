use super::*;
use crate::hub_v1::V3RuntimeStreamObservation;
use futures_util::{stream, Stream, StreamExt};
use routecodex_v3_error::{V3Error01SourceRaised, V3ErrorSourceKind, V3ExternalErrorKind};
use routecodex_v3_provider_responses::V3ProviderResponseHeader;
use routecodex_v3_provider_responses::{V3ProviderError, V3ProviderResp14Raw, V3ProviderSseStream};
use routecodex_v3_sse::build_v3_sse_transport_in_01_raw_chunk;

fn provider_sse_bytes<S>(source: S) -> V3ProviderSseStream
where
    S: Stream<Item = Result<Vec<u8>, V3ProviderError>> + Send + 'static,
{
    Box::pin(source.map(|item| item.map(Into::into)))
}

fn expect_ordinary_source<T>(result: V3DirectSourceResult<T>) -> V3Error01SourceRaised {
    match result {
        Err(Ok(source)) => source,
        Err(Err(fault)) => panic!("unexpected SDK fault: {fault:?}"),
        Ok(_) => panic!("expected an ordinary source"),
    }
}

fn expect_direct_value<T>(result: V3DirectSourceResult<T>) -> T {
    match result {
        Ok(value) => value,
        Err(Ok(source)) => panic!("unexpected ordinary source: {source:?}"),
        Err(Err(fault)) => panic!("unexpected SDK fault: {fault:?}"),
    }
}

#[tokio::test]
async fn direct_sse_preserves_empty_successful_terminals() {
    for (protocol, wire) in [
        (crate::hub_v1::V3HubProviderWireProtocol::Responses,
         b"data: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_empty\",\"status\":\"completed\",\"output\":[]}}\n\n".as_slice()),
        (crate::hub_v1::V3HubProviderWireProtocol::OpenAiChat,
         b"data: {\"id\":\"chat_empty\",\"object\":\"chat.completion.chunk\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n".as_slice()),
        (crate::hub_v1::V3HubProviderWireProtocol::Anthropic,
         b"event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n".as_slice()),
    ] {
        let source: V3ProviderSseStream = provider_sse_bytes(stream::iter([Ok(wire.to_vec())]));
        let mut accepted = guard_initial_direct_sse_provider_failure_with_timeout(
            "provider", source, std::time::Duration::from_secs(1), None, protocol,
        ).await.expect("empty successful terminal must remain representable");
        assert_eq!(accepted.next().await.unwrap().unwrap(), wire);
        assert!(accepted.next().await.is_none());
    }
}

#[test]
fn direct_sse_registered_response_metadata_extension_is_not_a_commit_or_failure() {
    // `response.metadata` (provider devsail) is a provider-owned metadata
    // frame with no client-visible output. On the DIRECT precommit guard it
    // must classify as a registered extension: no
    // `provider_response_sse_event_invalid`, and no StartClientStream
    // commit authority (metadata alone cannot certify a first frame).
    let frame = b"event: response.metadata\ndata: {\"type\":\"response.metadata\",\"sequence_number\":6,\"response_id\":\"resp_x\",\"metadata\":{\"openai_chatgpt_moderation_metadata\":{\"prompt\":{}}}}\n\n";
    let action = expect_direct_value(direct_sse_frame_provider_failure_source(
        "devsail",
        routecodex_v3_sse::SseIncrementalDecoder::new(
            routecodex_v3_sse::SseTransportLimits::default(),
        )
        .push(build_v3_sse_transport_in_01_raw_chunk(frame))
        .expect("test frame must decode")
        .into_iter()
        .next()
        .expect("test frame must produce one SSE frame")
        .frame()
        .fields(),
        None,
        crate::hub_v1::V3HubProviderWireProtocol::Responses,
    ));
    assert_eq!(action, DirectSseInitialFrameAction::ContinueBuffering);
}

#[tokio::test]
async fn direct_sse_registered_response_metadata_extension_is_replayed_verbatim() {
    // Transparent-passthrough lock for the DIRECT path: a stream whose first
    // frame is the registered `response.metadata` extension followed by real
    // output must replay the buffered metadata frame byte-for-byte when the
    // first real output frame commits the client stream, and must not report
    // a provider failure. The real devsail order is exercised in the relay
    // integration test.
    let expected = concat!(
        "event: response.metadata\n",
        "data: {\"type\":\"response.metadata\",\"sequence_number\":6,\"response_id\":\"resp_x\",\"metadata\":{\"openai_chatgpt_moderation_metadata\":{\"prompt\":{}}}}\n\n",
        "event: response.output_text.delta\n",
        "data: {\"type\":\"response.output_text.delta\",\"delta\":\"ok\"}\n\n",
    )
    .as_bytes()
    .to_vec();
    let source: V3ProviderSseStream = provider_sse_bytes(stream::iter([Ok(expected.clone())]));
    let mut accepted = guard_initial_direct_sse_provider_failure_with_timeout(
        "devsail",
        source,
        std::time::Duration::from_secs(1),
        None,
        crate::hub_v1::V3HubProviderWireProtocol::Responses,
    )
    .await
    .expect("registered response.metadata extension must not surface a provider failure");
    let first = accepted.next().await.unwrap().unwrap();
    assert_eq!(
        first, expected,
        "the buffered registered extension frame must be replayed verbatim"
    );
    assert!(accepted.next().await.is_none());
}

#[tokio::test]
async fn direct_sse_unregistered_responses_event_alone_fails_without_fake_completion() {
    // An unknown non-error event alone carries no client output or terminal;
    // precommit keeps buffering and reports empty-stream failure at EOF.
    for frame in [
        b"event: response.metadat\ndata: {\"type\":\"response.metadat\",\"sequence_number\":6}\n\n".as_slice(),
        b"event: provider_private.websocket_timing\ndata: {\"type\":\"provider_private.websocket_timing\",\"elapsed_ms\":12}\n\n".as_slice(),
    ] {
        let source: V3ProviderSseStream =
            provider_sse_bytes(stream::iter([Ok(frame.to_vec())]));
        let error = expect_ordinary_source(
            guard_initial_direct_sse_provider_failure_with_timeout(
                "provider",
                source,
                std::time::Duration::from_secs(1),
                None,
                crate::hub_v1::V3HubProviderWireProtocol::Responses,
            )
            .await,
        );
        assert_eq!(error.source_kind, V3ErrorSourceKind::ProviderFailure);
        assert_eq!(error.source_stage, "V3ProviderResp14Raw");
    }

    // When paired with a deliverable output + completed terminal, unknown
    // non-error extension events do not block the stream.
    let valid_with_unknown: V3ProviderSseStream = provider_sse_bytes(stream::iter([
        Ok(b"event: response.metadat\ndata: {\"type\":\"response.metadat\",\"sequence_number\":6}\n\n".to_vec()),
        Ok(b"event: response.output_text.delta\ndata: {\"type\":\"response.output_text.delta\",\"delta\":\"ok\"}\n\n".to_vec()),
        Ok(b"event: response.completed\ndata: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_ok\",\"status\":\"completed\",\"output\":[{\"type\":\"message\",\"role\":\"assistant\",\"content\":[{\"type\":\"output_text\",\"text\":\"ok\"}]}]}}\n\n".to_vec()),
    ]));
    assert!(guard_initial_direct_sse_provider_failure_with_timeout(
        "provider",
        valid_with_unknown,
        std::time::Duration::from_secs(1),
        None,
        crate::hub_v1::V3HubProviderWireProtocol::Responses,
    )
    .await
    .is_ok());
}

#[tokio::test]
async fn direct_sse_response_metadata_only_stream_does_not_fabricate_success() {
    // A metadata-only stream carries no client output and no terminal. It
    // must not manufacture a successful response: the precommit guard keeps
    // buffering and reports the explicit empty-stream failure.
    let source: V3ProviderSseStream = provider_sse_bytes(stream::iter([Ok(
        b"event: response.metadata\ndata: {\"type\":\"response.metadata\",\"sequence_number\":6,\"metadata\":{\"openai_chatgpt_moderation_metadata\":{}}}\n\n"
            .to_vec(),
    )]));
    let error = expect_ordinary_source(
        guard_initial_direct_sse_provider_failure_with_timeout(
            "devsail",
            source,
            std::time::Duration::from_secs(1),
            None,
            crate::hub_v1::V3HubProviderWireProtocol::Responses,
        )
        .await,
    );
    assert_eq!(error.source_kind, V3ErrorSourceKind::ProviderFailure);
    assert_eq!(error.code, "provider_response_sse_empty");
}

#[test]
fn direct_sse_frame_interval_timeout_uses_provider_cold_start_budget() {
    assert_eq!(
        v3_direct_sse_frame_interval_timeout(Some(900_000)),
        std::time::Duration::from_secs(900)
    );
    assert_eq!(
        v3_direct_sse_frame_interval_timeout(None),
        v3_direct_sse_default_timeout()
    );
}

#[test]
fn direct_provider_response_compat_applies_chat_profile_owner() {
    // chat:minimax response compat strips the minimax provider sentinel.
    // The Direct path must reach the same owner Relay uses, so the sentinel
    // must be gone after the plan-selected compat step.
    let payload = serde_json::json!({
        "choices": [{
            "index": 0,
            "message": { "role": "assistant", "content": "hello ]<]minimax[>[ world" }
        }]
    });
    let compat = expect_direct_value(apply_direct_provider_response_compat(
        payload,
        "chat:minimax",
        crate::hub_v1::V3HubProviderWireProtocol::OpenAiChat,
        "req-minimax-compat",
        None,
    ));
    assert_eq!(
        compat["choices"][0]["message"]["content"],
        serde_json::json!("hello  world")
    );
}

#[test]
fn direct_provider_response_compat_harvests_glm_text_tool_call_on_json() {
    // `chat:glm` provider response compat harvests a text tool call from
    // the assistant message's reasoning text. Before the Direct chat flip
    // this ran on Relay; Direct must reach the same owner or a chat-wire
    // GLM provider silently loses its tool call on the JSON path.
    let payload = serde_json::json!({
        "choices": [{
            "index": 0,
            "message": {
                "role": "assistant",
                "content": "",
                "reasoning_content": "<tool_call><invoke name=\"exec_command\"><parameter name=\"cmd\">pwd</parameter></invoke></tool_call>"
            },
            "finish_reason": "stop"
        }]
    });
    let compat = expect_direct_value(apply_direct_provider_response_compat(
        payload,
        "chat:glm",
        crate::hub_v1::V3HubProviderWireProtocol::OpenAiChat,
        "req-glm-harvest",
        None,
    ));
    let calls = compat["choices"][0]["message"]["tool_calls"]
        .as_array()
        .unwrap_or_else(|| panic!("chat:glm must harvest a tool call: {compat}"));
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0]["function"]["name"], "exec_command");
    assert_eq!(compat["choices"][0]["finish_reason"], "tool_calls");
}

#[test]
fn direct_provider_response_compat_glm_sse_chunk_matches_relay_contract() {
    // The SSE compat owner runs on the projected chat chunk on both Relay
    // (`openai_chat_relay_runtime.rs` project_sse_event_payload) and Direct.
    // A `chat.completion.chunk` carries `delta`, not `message`, so the GLM
    // reasoning-text harvest is a no-op on a stream chunk for both paths.
    // Pin that shared contract so the Direct SSE placement cannot silently
    // drift away from Relay's ordering.
    let chunk = serde_json::json!({
        "object": "chat.completion.chunk",
        "choices": [{
            "index": 0,
            "delta": {"reasoning_content": "<tool_call><invoke name=\"exec_command\"><parameter name=\"cmd\">pwd</parameter></invoke></tool_call>"},
            "finish_reason": null
        }]
    });
    let compat = expect_direct_value(apply_direct_provider_response_compat(
        chunk.clone(),
        "chat:glm",
        crate::hub_v1::V3HubProviderWireProtocol::OpenAiChat,
        "req-glm-sse",
        None,
    ));
    assert_eq!(
        compat, chunk,
        "a delta-shaped chunk must pass through unchanged, matching Relay's projected-chunk placement"
    );
}

#[test]
fn direct_provider_response_compat_passthrough_leaves_payload_untouched() {
    let payload = serde_json::json!({
        "choices": [{"message": {"role": "assistant", "content": "plain"}}]
    });
    let compat = expect_direct_value(apply_direct_provider_response_compat(
        payload.clone(),
        "chat:openai",
        crate::hub_v1::V3HubProviderWireProtocol::OpenAiChat,
        "req-openai-compat",
        None,
    ));
    assert_eq!(compat, payload);
}

#[tokio::test]
async fn missing_content_type_is_explicit_error() {
    let result = project_provider_raw_to_client_payload(V3ProviderResp14Raw::from_json(
        "req",
        "test",
        200,
        Vec::new(),
        br#"{"id":"resp"}"#.to_vec(),
    ))
    .await;
    assert!(result.is_err());
}

#[tokio::test]
async fn direct_json_empty_complete_response_is_provider_failure() {
    let raw = V3ProviderResp14Raw::from_json(
        "req",
        "provider",
        200,
        vec![V3ProviderResponseHeader {
            name: "content-type".to_string(),
            value: b"application/json".to_vec(),
        }],
        br#"{"id":"resp_empty","object":"response","status":"completed","output":[]}"#.to_vec(),
    );
    let error = expect_ordinary_source(project_provider_raw_to_client_payload(raw).await);
    assert_eq!(error.source_kind, V3ErrorSourceKind::ProviderFailure);
    assert_eq!(error.code, "provider_response_empty");
}

#[test]
fn direct_json_compat_keeps_non_object_body_on_provider_error_lane() {
    let plan = crate::direct_response_hooks::V3DirectResponseCompatPlan {
        provider_protocol: crate::hub_v1::V3HubProviderWireProtocol::OpenAiChat,
        canonical_model_id: "fixture".to_owned(),
        blocks: Vec::new(),
        provider_compat_profile: Some("chat:openai".to_owned()),
        custom_tool_function_binding: None,
    };
    let source =
        expect_ordinary_source(super::protocol_helpers::project_direct_json_provider_body(
            b"[]",
            "provider",
            "request",
            200,
            false,
            false,
            plan.provider_response_compat_profile(),
            &plan,
            false,
        ));
    assert_eq!(source.source_kind, V3ErrorSourceKind::ProviderFailure);
    assert_eq!(source.code, "provider_response_empty");
}

#[tokio::test]
async fn direct_json_text_response_still_projects() {
    let raw = V3ProviderResp14Raw::from_json(
        "req",
        "provider",
        200,
        vec![V3ProviderResponseHeader {
            name: "content-type".to_string(),
            value: b"application/json".to_vec(),
        }],
        br#"{"id":"resp_ok","object":"response","status":"completed","output":[{"type":"message","content":[{"type":"output_text","text":"hi"}]}]}"#
            .to_vec(),
    );
    let projection = project_provider_raw_to_client_payload(raw)
        .await
        .expect("a text-bearing Direct JSON response must still project");
    let V3ProviderAttemptBody::Json(body) = projection.attempt_payload.body else {
        panic!("expected Direct JSON body");
    };
    assert_eq!(body["output"][0]["content"][0]["text"], "hi");
}
#[tokio::test]
async fn direct_sse_response_failed_projects_provider_error_before_client_stream() {
    let raw = V3ProviderResp14Raw::from_sse(
        "req".to_string(),
        "provider".to_string(),
        200,
        vec![V3ProviderResponseHeader {
            name: "content-type".to_string(),
            value: b"text/event-stream".to_vec(),
        }],
        provider_sse_bytes(stream::iter(vec![Ok::<Vec<u8>, V3ProviderError>(
            b"event: response.failed\ndata: {\"type\":\"response.failed\",\"response\":{\"status\":\"failed\",\"error\":{\"code\":\"HTTP_429\",\"message\":\"provider quota exceeded\"}}}\n\n".to_vec(),
        )])),
    );

    let error = expect_ordinary_source(project_provider_raw_to_client_payload(raw).await);
    assert_eq!(error.source_kind, V3ErrorSourceKind::ProviderFailure);
    assert_eq!(error.source_stage, "V3ProviderResp14Raw");
    assert_eq!(error.code, "HTTP_429");
    assert!(error.message.contains("provider quota exceeded"));
}

#[tokio::test]
async fn direct_sse_response_cancelled_projects_provider_error_before_client_stream() {
    let raw = V3ProviderResp14Raw::from_sse(
        "req".to_string(),
        "provider".to_string(),
        200,
        vec![V3ProviderResponseHeader {
            name: "content-type".to_string(),
            value: b"text/event-stream".to_vec(),
        }],
        provider_sse_bytes(stream::iter(vec![Ok::<Vec<u8>, V3ProviderError>(
            b"event: response.cancelled\ndata: {\"type\":\"response.cancelled\",\"response\":{\"status\":\"cancelled\",\"error\":{\"code\":\"provider_cancelled\",\"message\":\"provider cancelled before commit\"}}}\n\n".to_vec(),
        )])),
    );

    let error = expect_ordinary_source(project_provider_raw_to_client_payload(raw).await);
    assert_eq!(error.source_kind, V3ErrorSourceKind::ProviderFailure);
    assert_eq!(error.source_stage, "V3ProviderResp14Raw");
    assert_eq!(error.code, "provider_cancelled");
    assert!(error.message.contains("provider cancelled before commit"));
}

#[tokio::test]
async fn direct_sse_created_then_failed_still_projects_provider_error_before_client_stream() {
    let raw = V3ProviderResp14Raw::from_sse(
        "req".to_string(),
        "provider".to_string(),
        200,
        vec![V3ProviderResponseHeader {
            name: "content-type".to_string(),
            value: b"text/event-stream".to_vec(),
        }],
        provider_sse_bytes(stream::iter(vec![Ok::<Vec<u8>, V3ProviderError>(
            b"event: response.created\ndata: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_1\",\"status\":\"in_progress\"}}\n\nevent: response.failed\ndata: {\"type\":\"response.failed\",\"response\":{\"status\":\"failed\",\"error\":{\"code\":\"insufficient_quota\",\"message\":\"quota stopped after created\"}}}\n\n".to_vec(),
        )])),
    );

    let error = expect_ordinary_source(project_provider_raw_to_client_payload(raw).await);
    assert_eq!(error.source_kind, V3ErrorSourceKind::ProviderFailure);
    assert_eq!(error.code, "insufficient_quota");
    assert!(error.message.contains("quota stopped after created"));
}

#[tokio::test]
async fn direct_sse_empty_output_item_then_failed_projects_error_before_client_commit() {
    let raw = V3ProviderResp14Raw::from_sse(
        "req".to_string(),
        "provider".to_string(),
        201,
        vec![V3ProviderResponseHeader {
            name: "content-type".to_string(),
            value: b"text/event-stream".to_vec(),
        }],
        provider_sse_bytes(stream::iter(vec![
            Ok::<Vec<u8>, V3ProviderError>(
                b"event: response.output_item.added\ndata: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"type\":\"message\",\"status\":\"in_progress\",\"content\":[]}}\n\n".to_vec(),
            ),
            Ok::<Vec<u8>, V3ProviderError>(
                b"event: response.failed\ndata: {\"type\":\"response.failed\",\"response\":{\"status\":\"failed\",\"error\":{\"code\":\"provider_failed\",\"message\":\"provider failed after empty lifecycle frame\"}}}\n\n".to_vec(),
            ),
        ])),
    );

    let error = expect_ordinary_source(project_provider_raw_to_client_payload(raw).await);
    assert_eq!(error.source_kind, V3ErrorSourceKind::ProviderFailure);
    assert_eq!(error.code, "provider_failed");
}

#[tokio::test]
async fn direct_sse_empty_output_item_then_eof_projects_error_before_client_commit() {
    let raw = V3ProviderResp14Raw::from_sse(
        "req".to_string(),
        "provider".to_string(),
        201,
        vec![V3ProviderResponseHeader {
            name: "content-type".to_string(),
            value: b"text/event-stream".to_vec(),
        }],
        provider_sse_bytes(stream::iter(vec![Ok::<Vec<u8>, V3ProviderError>(
            b"event: response.output_item.added\ndata: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"type\":\"message\",\"status\":\"in_progress\",\"content\":[]}}\n\n".to_vec(),
        )])),
    );

    let error = expect_ordinary_source(project_provider_raw_to_client_payload(raw).await);
    assert_eq!(error.source_kind, V3ErrorSourceKind::ProviderFailure);
    assert_eq!(error.code, "provider_response_sse_empty");
}

#[tokio::test]
async fn direct_sse_devsail_response_metadata_stream_projects_complete_response() {
    // Full public-entry DIRECT lock for the real devsail stream order:
    // created, in_progress, output_item.added, content_part.added,
    // output_text.delta, response.metadata, output_text.done,
    // content_part.done, output_item.done, completed. The registered
    // `response.metadata` extension must be forwarded verbatim and the
    // attempt must complete as a normal successful SSE body, never as a
    // `provider_response_sse_event_invalid` provider failure.
    let metadata_frame = "event: response.metadata\ndata: {\"type\":\"response.metadata\",\"sequence_number\":6,\"response_id\":\"resp_devsail\",\"metadata\":{\"openai_chatgpt_moderation_metadata\":{\"prompt\":{}}}}\n\n";
    let raw = V3ProviderResp14Raw::from_sse(
        "req".to_string(),
        "devsail".to_string(),
        200,
        vec![V3ProviderResponseHeader {
            name: "content-type".to_string(),
            value: b"text/event-stream".to_vec(),
        }],
        provider_sse_bytes(stream::iter(vec![Ok::<Vec<u8>, V3ProviderError>(concat!(
            "event: response.created\n",
            "data: {\"type\":\"response.created\",\"sequence_number\":0,\"response\":{\"id\":\"resp_devsail\",\"status\":\"in_progress\"}}\n\n",
            "event: response.in_progress\n",
            "data: {\"type\":\"response.in_progress\",\"sequence_number\":1,\"response\":{\"id\":\"resp_devsail\",\"status\":\"in_progress\"}}\n\n",
            "event: response.output_item.added\n",
            "data: {\"type\":\"response.output_item.added\",\"sequence_number\":2,\"output_index\":0,\"item\":{\"id\":\"msg_devsail\",\"type\":\"message\",\"status\":\"in_progress\",\"content\":[]}}\n\n",
            "event: response.content_part.added\n",
            "data: {\"type\":\"response.content_part.added\",\"sequence_number\":3,\"item_id\":\"msg_devsail\",\"output_index\":0,\"content_index\":0,\"part\":{\"type\":\"output_text\",\"text\":\"\"}}\n\n",
            "event: response.output_text.delta\n",
            "data: {\"type\":\"response.output_text.delta\",\"sequence_number\":4,\"item_id\":\"msg_devsail\",\"output_index\":0,\"content_index\":0,\"delta\":\"ok\"}\n\n",
            "event: response.metadata\n",
            "data: {\"type\":\"response.metadata\",\"sequence_number\":6,\"response_id\":\"resp_devsail\",\"metadata\":{\"openai_chatgpt_moderation_metadata\":{\"prompt\":{}}}}\n\n",
            "event: response.output_text.done\n",
            "data: {\"type\":\"response.output_text.done\",\"sequence_number\":7,\"item_id\":\"msg_devsail\",\"output_index\":0,\"content_index\":0,\"text\":\"ok\"}\n\n",
            "event: response.content_part.done\n",
            "data: {\"type\":\"response.content_part.done\",\"sequence_number\":8,\"item_id\":\"msg_devsail\",\"output_index\":0,\"content_index\":0,\"part\":{\"type\":\"output_text\",\"text\":\"ok\"}}\n\n",
            "event: response.output_item.done\n",
            "data: {\"type\":\"response.output_item.done\",\"sequence_number\":9,\"output_index\":0,\"item\":{\"id\":\"msg_devsail\",\"type\":\"message\",\"status\":\"completed\",\"content\":[{\"type\":\"output_text\",\"text\":\"ok\"}]}}\n\n",
            "event: response.completed\n",
            "data: {\"type\":\"response.completed\",\"sequence_number\":10,\"response\":{\"id\":\"resp_devsail\",\"status\":\"completed\",\"output\":[{\"type\":\"message\",\"id\":\"msg_devsail\",\"status\":\"completed\",\"content\":[{\"type\":\"output_text\",\"text\":\"ok\"}]}]}}\n\n",
        )
        .as_bytes()
        .to_vec())])),
    );

    let projection = project_provider_raw_to_client_payload(raw)
        .await
        .expect("response.metadata must not fail an otherwise valid devsail DIRECT stream");
    match projection.attempt_payload.body {
        V3ProviderAttemptBody::Sse(mut stream) => {
            let chunk = stream.next().await.unwrap().unwrap();
            let text = std::str::from_utf8(&chunk).unwrap();
            assert!(
                text.contains(metadata_frame),
                "registered response.metadata frame must be forwarded verbatim: {text}"
            );
            assert!(text.contains("\"delta\":\"ok\""), "{text}");
            assert!(text.contains("response.completed"), "{text}");
            assert!(stream.next().await.is_none());
        }
        other => panic!("expected direct SSE body, got {other:?}"),
    }
}

#[tokio::test]
async fn direct_sse_first_non_failure_frame_replays_buffered_chunk() {
    let raw = V3ProviderResp14Raw::from_sse(
        "req".to_string(),
        "provider".to_string(),
        200,
        vec![V3ProviderResponseHeader {
            name: "content-type".to_string(),
            value: b"text/event-stream".to_vec(),
        }],
        provider_sse_bytes(stream::iter(vec![Ok::<Vec<u8>, V3ProviderError>(
            b"event: response.output_text.delta\ndata: {\"type\":\"response.output_text.delta\",\"delta\":\"ok\"}\n\nevent: response.completed\ndata: {\"type\":\"response.completed\",\"response\":{\"status\":\"completed\"}}\n\n".to_vec(),
        )])),
    );

    let projection = project_provider_raw_to_client_payload(raw).await.unwrap();
    match projection.attempt_payload.body {
        V3ProviderAttemptBody::Sse(mut stream) => {
            let chunk = stream.next().await.unwrap().unwrap();
            let text = std::str::from_utf8(&chunk).unwrap();
            assert!(text.contains("response.output_text.delta"), "{text}");
            assert!(text.contains("ok"), "{text}");
            assert!(stream.next().await.is_none());
        }
        other => panic!("expected direct SSE body, got {other:?}"),
    }
}

#[tokio::test]
async fn direct_sse_projection_starts_provider_attempt_before_provider_eof() {
    let raw = V3ProviderResp14Raw::from_sse(
        "req".to_string(),
        "provider".to_string(),
        200,
        vec![V3ProviderResponseHeader {
            name: "content-type".to_string(),
            value: b"text/event-stream".to_vec(),
        }],
        provider_sse_bytes(
            stream::iter(vec![Ok::<Vec<u8>, V3ProviderError>(concat!(
                "event: response.output_text.delta\n",
                "data: {\"type\":\"response.output_text.delta\",\"delta\":\"early\"}\n\n",
                "event: response.completed\n",
                "data: {\"type\":\"response.completed\",\"response\":{\"status\":\"completed\",\"output\":[{\"type\":\"message\",\"content\":[{\"type\":\"output_text\",\"text\":\"early\"}]}]}}\n\n",
            ).as_bytes().to_vec())]),
        ),
    );

    let projection = project_provider_raw_to_client_payload(raw).await.unwrap();
    let V3ProviderAttemptBody::Sse(mut stream) = projection.attempt_payload.body else {
        panic!("expected provider-attempt SSE body");
    };
    let chunk = tokio::time::timeout(std::time::Duration::from_millis(100), stream.next())
        .await
        .expect("provider-attempt stream must start before provider EOF")
        .expect("provider first chunk must be forwarded")
        .expect("provider first chunk must be valid");
    assert!(std::str::from_utf8(&chunk).unwrap().contains("early"));
}

#[tokio::test]
async fn direct_sse_projection_does_not_turn_missing_terminal_into_silent_eof() {
    let first =
        b"data: {\"type\":\"response.output_text.delta\",\"delta\":\"partial\"}\n\n".to_vec();
    let mut stream = observed_sse_client_stream_with_timeout(
        "provider".to_string(),
        provider_sse_bytes(stream::iter(vec![Ok::<Vec<u8>, V3ProviderError>(first)])),
        V3RuntimeStreamObservation::default(),
        std::time::Duration::from_millis(100),
        None,
    );

    assert!(stream.next().await.expect("first frame").is_ok());
    let error = expect_ordinary_source(
        stream
            .next()
            .await
            .expect("missing terminal must emit an explicit error"),
    );
    assert_eq!(error.source_kind, V3ErrorSourceKind::ProviderFailure);
    assert_eq!(error.code, "provider_response_sse_stream");
    assert!(error.message.contains("without a terminal semantic event"));
}

#[tokio::test]
async fn direct_sse_projection_times_out_after_provider_stalls_between_frames() {
    let first = b"data: {\"type\":\"response.output_text.delta\",\"delta\":\"early\"}\n\n".to_vec();
    let mut stream = observed_sse_client_stream_with_timeout(
        "provider".to_string(),
        provider_sse_bytes(
            stream::iter(vec![Ok::<Vec<u8>, V3ProviderError>(first)])
                .chain(futures_util::stream::pending()),
        ),
        V3RuntimeStreamObservation::default(),
        std::time::Duration::from_millis(20),
        None,
    );
    let first = stream
        .next()
        .await
        .expect("first frame")
        .expect("valid first frame");
    assert!(std::str::from_utf8(&first).unwrap().contains("early"));
    let error = expect_ordinary_source(
        stream
            .next()
            .await
            .expect("mid-stream stall must become an explicit error"),
    );
    assert_eq!(error.code, "provider_response_sse_inter_event_timeout");
}

#[tokio::test]
async fn direct_sse_projection_times_out_when_provider_only_sends_keepalives() {
    let first = b"data: {\"type\":\"response.output_text.delta\",\"delta\":\"early\"}\n\n".to_vec();
    let keepalives = futures_util::stream::unfold((), |_| async {
        tokio::time::sleep(std::time::Duration::from_millis(2)).await;
        Some((
            Ok::<Vec<u8>, V3ProviderError>(b": keepalive\n\n".to_vec()),
            (),
        ))
    });
    let mut stream = observed_sse_client_stream_with_timeout(
        "provider".to_string(),
        provider_sse_bytes(
            stream::iter(vec![Ok::<Vec<u8>, V3ProviderError>(first)]).chain(keepalives),
        ),
        V3RuntimeStreamObservation::default(),
        std::time::Duration::from_millis(20),
        None,
    );
    assert!(stream.next().await.expect("first frame").is_ok());
    let result = tokio::time::timeout(std::time::Duration::from_millis(100), async {
        loop {
            match stream.next().await {
                Some(Ok(_)) => continue,
                Some(Err(error)) => break error,
                None => panic!("keepalive-only provider stream ended silently"),
            }
        }
    })
    .await
    .expect("keepalives must not suppress semantic timeout");
    let error = match result {
        Ok(source) => source,
        Err(fault) => panic!("unexpected SDK fault: {fault:?}"),
    };
    assert_eq!(error.code, "provider_response_sse_inter_event_timeout");
}

#[tokio::test]
async fn provider_http_429_keeps_external_identity_and_status() {
    let result = expect_ordinary_source(
        project_provider_raw_to_client_payload(V3ProviderResp14Raw::from_json(
            "req",
            "test-provider",
            429,
            vec![V3ProviderResponseHeader {
                name: "content-type".to_string(),
                value: b"application/json".to_vec(),
            }],
            br#"{"error":{"code":"rate_limit"}}"#.to_vec(),
        ))
        .await,
    );
    assert_eq!(result.source_kind, V3ErrorSourceKind::ProviderFailure);
    assert!(result.internal_error.is_none());
    let external = result.external_error.expect("external provider error");
    assert_eq!(external.status, Some(429));
    assert_eq!(external.provider_id.as_deref(), Some("test-provider"));
    assert_eq!(external.code.as_deref(), Some("HTTP_429"));
}

#[tokio::test]
async fn malformed_provider_json_keeps_external_identity() {
    let result = expect_ordinary_source(
        project_provider_raw_to_client_payload(V3ProviderResp14Raw::from_json(
            "req",
            "test-provider",
            200,
            vec![V3ProviderResponseHeader {
                name: "content-type".to_string(),
                value: b"application/json".to_vec(),
            }],
            b"not-json".to_vec(),
        ))
        .await,
    );
    assert_eq!(result.source_kind, V3ErrorSourceKind::ProviderFailure);
    assert!(result.internal_error.is_none());
    let external = result.external_error.expect("external provider error");
    assert_eq!(external.provider_id.as_deref(), Some("test-provider"));
    assert_eq!(
        external.code.as_deref(),
        Some("PROVIDER_RESPONSE_JSON_INVALID")
    );
}

#[tokio::test]
async fn inbound_sse_usage_extraction_records_chat_usage_into_stream_observation() {
    // SSE 在 inbound 层逐帧解码为 JSON，usage（含 cache）在同一处提取，
    // 写入流观测器；SSE 传输层本身不做任何语义观测。
    use futures_util::StreamExt;

    let provider_id = "test-provider".to_string();
    let stream = futures_util::stream::iter(vec![Ok::<_, routecodex_v3_provider_responses::V3ProviderError>(
        b"data: {\"id\":\"req-1\",\"object\":\"chat.completion.chunk\",\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"hi\"}}]}\n\ndata: {\"id\":\"req-1\",\"object\":\"chat.completion.chunk\",\"model\":\"m\",\"choices\":[],\"usage\":{\"prompt_tokens\":371,\"completion_tokens\":29,\"total_tokens\":400,\"prompt_tokens_details\":{\"cached_tokens\":256}}}\n\ndata: [DONE]\n\n"
            .to_vec(),
    )]);

    let usage_observation = V3RuntimeStreamObservation::default();
    let mut client_stream = observed_sse_client_stream(
        provider_id.clone(),
        provider_sse_bytes(stream),
        usage_observation.clone(),
        None,
        crate::hub_v1::V3HubProviderWireProtocol::OpenAiChat,
    );
    while client_stream.next().await.is_some() {}

    let snapshot = usage_observation.snapshot().expect("usage observation");
    let usage = snapshot
        .usage
        .expect("chat usage must be extracted at inbound");
    assert_eq!(usage.input_tokens, Some(371));
    assert_eq!(usage.output_tokens, Some(29));
    assert_eq!(usage.cached_tokens, Some(256));
    assert_eq!(usage.total_tokens, Some(400));
    // SSE 传输层不产生 timing 语义（timing 由调用方收口）。
    assert!(snapshot.timing.is_none());
}

#[tokio::test]
async fn guard_initial_direct_sse_provider_failure_times_out_on_hung_provider() {
    // 正向：provider 返回 200 但 SSE 首帧挂起（连接保持、无数据）时必须
    // fail-fast 归一化为 transport Error01（provider_response_sse_first_event_timeout），
    // 进入错误链触发 reselect/Error06，而不是无限等待 -> 客户端超时/EOF。
    let hung: V3ProviderSseStream = provider_sse_bytes(futures_util::stream::pending::<
        Result<Vec<u8>, V3ProviderError>,
    >());
    let result = guard_initial_direct_sse_provider_failure_with_timeout(
        "hung-provider",
        hung,
        std::time::Duration::from_millis(50),
        None,
        crate::hub_v1::V3HubProviderWireProtocol::Responses,
    )
    .await;
    let error = expect_ordinary_source(result);
    assert_eq!(error.source_kind, V3ErrorSourceKind::ProviderFailure);
    assert_eq!(
        error.code, "provider_response_sse_first_event_timeout",
        "expected first-event timeout error: {error:?}"
    );
    let external = error.external_error.expect("external provider link");
    assert_eq!(
        external.code.as_deref(),
        Some("PROVIDER_RESPONSE_SSE_FIRST_EVENT_TIMEOUT")
    );
    assert_eq!(external.provider_id.as_deref(), Some("hung-provider"));
}

#[tokio::test]
async fn guard_initial_direct_sse_provider_failure_does_not_extend_deadline_for_keepalives() {
    // 反向：transport keepalive 不能把“没有首个语义事件”的 provider
    // 变成无限等待；每个 keepalive 都会刷新 stream.next()，但不应刷新
    // 整段首语义事件 deadline。
    let keepalives = futures_util::stream::unfold((), |_| async {
        tokio::time::sleep(std::time::Duration::from_millis(2)).await;
        Some((
            Ok::<Vec<u8>, V3ProviderError>(b": keepalive\n\n".to_vec()),
            (),
        ))
    });
    let stream: V3ProviderSseStream = provider_sse_bytes(keepalives);
    let result = guard_initial_direct_sse_provider_failure_with_timeout(
        "keepalive-only-provider",
        stream,
        std::time::Duration::from_millis(30),
        None,
        crate::hub_v1::V3HubProviderWireProtocol::Responses,
    )
    .await;
    let error = expect_ordinary_source(result);
    assert_eq!(error.code, "provider_response_sse_first_event_timeout");
}

#[tokio::test]
async fn guard_initial_direct_sse_provider_failure_accepts_prompt_first_frame() {
    // 反向：正常 provider 在超时内给出首个语义事件（首个非前导事件 ->
    // StartClientStream）则放行并 replay 缓冲字节，不误杀健康 provider。
    use serde_json::json;
    let delta = json!({
        "type": "response.output_text.delta",
        "delta": "hi"
    });
    let wire = format!("data: {}\n\n", delta).into_bytes();
    let stream: V3ProviderSseStream =
        provider_sse_bytes(futures_util::stream::once(async move { Ok(wire) }));
    let mut guarded = guard_initial_direct_sse_provider_failure_with_timeout(
        "prompt-provider",
        stream,
        std::time::Duration::from_secs(5),
        None,
        crate::hub_v1::V3HubProviderWireProtocol::Responses,
    )
    .await
    .expect("prompt provider must not time out");
    let first = guarded.next().await.expect("replayed first chunk");
    assert!(first.is_ok());
    assert!(guarded.next().await.is_none());
}

#[tokio::test]
async fn direct_sse_guard_rejects_typed_responses_shape_before_client_commit() {
    let malformed =
        b"data: {\"type\":\"response.output_item.done\",\"item\":\"not-an-object\"}\n\n".to_vec();
    let stream: V3ProviderSseStream =
        provider_sse_bytes(futures_util::stream::once(async move { Ok(malformed) }));
    let result = guard_initial_direct_sse_provider_failure_with_timeout(
        "malformed-provider",
        stream,
        std::time::Duration::from_secs(5),
        None,
        crate::hub_v1::V3HubProviderWireProtocol::Responses,
    )
    .await;
    let error = expect_ordinary_source(result);
    assert_eq!(error.source_kind, V3ErrorSourceKind::ProviderFailure);
    assert_eq!(error.code, "provider_response_sse_event_invalid");
    assert!(!error.message.is_empty());
}

#[tokio::test]
async fn direct_sse_guard_accepts_structured_function_call_arguments_before_client_commit() {
    let compatible = b"data: {\"type\":\"response.output_item.done\",\"item\":{\"type\":\"function_call\",\"call_id\":\"call_1\",\"name\":\"apply_patch\",\"arguments\":{\"patch\":\"*** Begin Patch\"}}}\n\ndata: {\"type\":\"response.completed\",\"response\":{\"status\":\"completed\",\"output\":[{\"type\":\"function_call\",\"call_id\":\"call_1\",\"name\":\"apply_patch\",\"arguments\":{\"patch\":\"*** Begin Patch\"}}]}}\n\n".to_vec();
    let stream: V3ProviderSseStream =
        provider_sse_bytes(futures_util::stream::once(async move { Ok(compatible) }));
    let mut guarded = guard_initial_direct_sse_provider_failure_with_timeout(
        "structured-arguments-provider",
        stream,
        std::time::Duration::from_secs(5),
        None,
        crate::hub_v1::V3HubProviderWireProtocol::Responses,
    )
    .await
    .expect("structured function_call arguments are syntax-compatible");
    assert!(guarded.next().await.is_some());
}

#[tokio::test]
async fn direct_sse_guard_rejects_untyped_cc_sol_frame_before_client_commit() {
    let malformed = b"data: {\"unexpected\":\"cc-sol-envelope\"}

"
    .to_vec();
    let stream: V3ProviderSseStream =
        provider_sse_bytes(futures_util::stream::once(async move { Ok(malformed) }));
    let result = guard_initial_direct_sse_provider_failure_with_timeout(
        "cc-sol",
        stream,
        std::time::Duration::from_secs(5),
        Some("responses:thinking-tags"),
        crate::hub_v1::V3HubProviderWireProtocol::Responses,
    )
    .await;
    let error = expect_ordinary_source(result);
    assert_eq!(error.source_kind, V3ErrorSourceKind::ProviderFailure);
    assert_eq!(error.code, "provider_response_sse_event_invalid");
}

#[tokio::test]
async fn direct_sse_guard_uses_provider_protocol_for_openai_chat_first_frame() {
    let chat_chunk = b"data: {\"id\":\"chatcmpl_protocol\",\"object\":\"chat.completion.chunk\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"ok\"},\"finish_reason\":null}]}\n\n".to_vec();
    let stream: V3ProviderSseStream =
        provider_sse_bytes(futures_util::stream::once(async move { Ok(chat_chunk) }));
    let mut guarded = guard_initial_direct_sse_provider_failure_with_timeout(
        "chat-provider",
        stream,
        std::time::Duration::from_secs(5),
        None,
        crate::hub_v1::V3HubProviderWireProtocol::OpenAiChat,
    )
    .await
    .expect("OpenAI Chat first frame must use the Chat codec");
    assert!(guarded.next().await.is_some());
}

#[tokio::test]
async fn direct_sse_projection_keeps_post_first_frame_provider_error_on_live_stream() {
    let first =
        b"data: {\"type\":\"response.output_text.delta\",\"delta\":\"partial\"}\n\n".to_vec();
    let source: V3ProviderSseStream = provider_sse_bytes(futures_util::stream::iter(vec![
        Ok(first),
        Err(V3ProviderError::ResponseBody {
            request_id: "req".to_string(),
            provider_id: "provider".to_string(),
            reason: "upstream closed stream".to_string(),
        }),
    ]));
    let raw = V3ProviderResp14Raw::from_sse(
        "req".to_string(),
        "provider".to_string(),
        200,
        vec![V3ProviderResponseHeader {
            name: "content-type".to_string(),
            value: b"text/event-stream".to_vec(),
        }],
        source,
    );
    let projection = project_provider_raw_to_client_payload(raw)
        .await
        .expect("first semantic frame admits the Direct client stream");
    let V3ProviderAttemptBody::Sse(mut stream) = projection.attempt_payload.body else {
        panic!("post-first-frame provider failure must remain on the live SSE stream");
    };
    assert!(stream.next().await.expect("first frame").is_ok());
    let error = expect_ordinary_source(
        stream
            .next()
            .await
            .expect("provider failure must not become silent EOF"),
    );
    assert_eq!(error.source_kind, V3ErrorSourceKind::ProviderFailure);
    assert_eq!(error.code, "provider_response_body_error");
}

/// The Error01 source code and the external link code describe the same
/// provider failure, so they must stay aligned. Downstream projections
/// (`webui_observability/projection.rs`, `live_snapshot.rs`,
/// `routecodex-v3-error/src/active_keys.rs`,
/// `routecodex-v3-admin/src/api/observability/row_projection.rs`) branch on the
/// contract code `provider_response_body_error`; an upper-case alias makes
/// those lanes unreachable.
#[tokio::test]
async fn direct_sse_post_first_frame_body_failure_keeps_external_code_on_contract_code() {
    let first =
        b"data: {\"type\":\"response.output_text.delta\",\"delta\":\"partial\"}\n\n".to_vec();
    let source: V3ProviderSseStream = provider_sse_bytes(futures_util::stream::iter(vec![
        Ok(first),
        Err(V3ProviderError::ResponseBody {
            request_id: "req".to_string(),
            provider_id: "provider".to_string(),
            reason: "upstream closed stream".to_string(),
        }),
    ]));
    let raw = V3ProviderResp14Raw::from_sse(
        "req".to_string(),
        "provider".to_string(),
        200,
        vec![V3ProviderResponseHeader {
            name: "content-type".to_string(),
            value: b"text/event-stream".to_vec(),
        }],
        source,
    );
    let projection = project_provider_raw_to_client_payload(raw)
        .await
        .expect("first semantic frame admits the Direct client stream");
    let V3ProviderAttemptBody::Sse(mut stream) = projection.attempt_payload.body else {
        panic!("post-first-frame provider failure must remain on the live SSE stream");
    };
    assert!(stream.next().await.expect("first frame").is_ok());
    let error = expect_ordinary_source(
        stream
            .next()
            .await
            .expect("provider failure must not become silent EOF"),
    );
    let external = error
        .external_error
        .as_ref()
        .expect("the provider body failure must carry its typed external link");
    assert_eq!(external.kind, V3ExternalErrorKind::Provider);
    assert_eq!(
        external.code.as_deref(),
        Some(error.code.as_str()),
        "the external link code must be the same identity as the source code: {error:?}"
    );
    assert_eq!(
        external.code.as_deref(),
        Some("provider_response_body_error"),
        "the external link code must be the contract code the projections branch on: {error:?}"
    );
}

#[tokio::test]
async fn direct_json_cc_sol_thinking_tags_follow_compatibility_profile() {
    let raw = V3ProviderResp14Raw::from_json(
        "req",
        "cc-sol",
        200,
        vec![V3ProviderResponseHeader {
            name: "content-type".to_string(),
            value: b"application/json".to_vec(),
        }],
        br#"{"id":"resp_1","output":[{"type":"message","text":"<thinking>plan</thinking>answer"}],"tail":"<thinking>open"}"#.to_vec(),
    )
    .with_compatibility_profile(Some("responses:thinking-tags".to_string()));
    let projection = project_provider_raw_to_client_payload(raw).await.unwrap();
    let V3ProviderAttemptBody::Json(body) = projection.attempt_payload.body else {
        panic!("expected JSON provider-attempt body");
    };
    assert_eq!(body["output"][0]["text"], "answer");
    assert_eq!(body["output"][0]["reasoning_content"], "plan");
    assert_eq!(body["tail"], "open");
    assert!(!body.to_string().contains("<thinking>"));
}

#[test]
fn direct_sse_cc_sol_compat_accepts_compact_data_prefix() {
    let chunk = b"data:{\"text\":\"<thinking>plan</thinking>answer\"}\n\n";
    let projected = apply_cc_sol_thinking_tags_to_sse_chunk(chunk);
    let text = String::from_utf8(projected).expect("utf8 SSE chunk");
    assert!(text.starts_with("data:{"));
    assert!(text.contains("\"text\":\"answer\""));
    assert!(text.contains("\"reasoning_content\":\"plan\""));
    assert!(!text.contains("<thinking>"));
}

#[tokio::test]
async fn direct_sse_cc_sol_compat_projects_split_crlf_event_before_stream_end() {
    let source = provider_sse_bytes(stream::iter([
        Ok(b"data: {\"type\":\"response.output_text.delta\",\"delta\":\"<thinking>plan".to_vec()),
        Ok(b"</thinking>answer\"}\r\n\r".to_vec()),
        Ok(b"\n".to_vec()),
    ]));
    let mut observed = observed_sse_client_stream(
        "cc-sol".to_string(),
        source,
        V3RuntimeStreamObservation::default(),
        Some("responses:thinking-tags"),
        crate::hub_v1::V3HubProviderWireProtocol::Responses,
    );
    assert!(expect_direct_value(observed.next().await.unwrap()).is_empty());
    assert!(expect_direct_value(observed.next().await.unwrap()).is_empty());
    let projected = expect_direct_value(observed.next().await.unwrap());
    let text = std::str::from_utf8(&projected).expect("utf8 SSE chunk");
    assert!(text.contains("\"delta\":\"answer\""), "{text}");
    assert!(text.contains("\"reasoning_content\":\"plan\""), "{text}");
}

#[tokio::test]
async fn direct_sse_cc_sol_compat_retains_typed_provider_error_for_truncated_frame() {
    let source = provider_sse_bytes(stream::iter([
        Ok(b"data: {\"type\":\"response.output_text.delta\",\"delta\":\"prefix\"}\n\n".to_vec()),
        Ok(b"data: {\"type\":\"response.output_text.delta\",\"delta\":\"truncated\n\n".to_vec()),
    ]));
    let mut observed = observed_sse_client_stream(
        "cc-sol".to_string(),
        source,
        V3RuntimeStreamObservation::default(),
        Some("responses:thinking-tags"),
        crate::hub_v1::V3HubProviderWireProtocol::Responses,
    );
    assert!(!expect_direct_value(observed.next().await.unwrap()).is_empty());
    assert!(expect_direct_value(observed.next().await.unwrap()).is_empty());
    let source = expect_ordinary_source(observed.next().await.unwrap());
    assert_eq!(source.source_kind, V3ErrorSourceKind::ProviderFailure);
    assert_eq!(source.code, "provider_response_sse_invalid");
    let external = source.external_error.unwrap();
    assert_eq!(external.provider_id.as_deref(), Some("cc-sol"));
    assert_eq!(
        external.code.as_deref(),
        Some("PROVIDER_RESPONSE_SSE_INVALID")
    );
    assert!(observed.next().await.is_none());
}

#[tokio::test]
async fn direct_json_body_labeled_text_event_stream_projects_as_json() {
    let raw = V3ProviderResp14Raw::from_json(
        "req-mislabeled-json".to_string(),
        "xingchiapi".to_string(),
        200,
        vec![V3ProviderResponseHeader {
            name: "content-type".to_string(),
            value: b"text/event-stream".to_vec(),
        }],
        br#"{"id":"resp_1","object":"response","status":"completed","output":[{"type":"message","role":"assistant","content":[{"type":"output_text","text":"ok"}]}]}"#.to_vec(),
    );
    let projection = project_provider_raw_to_client_payload(raw).await.unwrap();
    assert_eq!(
        projection
            .attempt_payload
            .headers
            .get("content-type")
            .map(String::as_str),
        Some("application/json")
    );
    let V3ProviderAttemptBody::Json(body) = projection.attempt_payload.body else {
        panic!("expected JSON provider-attempt body");
    };
    assert_eq!(body["id"], "resp_1");
}
