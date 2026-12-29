use routecodex_v3_protocol_ir::anthropic_codec::V3AnthropicResponsesProjectionContext;
use routecodex_v3_protocol_ir::projection_drop_log::V3ProjectionDropRecord;
use routecodex_v3_protocol_ir::relay_provider_sse::{
    apply_relay_responses_typed_event, build_relay_responses_terminal_response,
    extract_relay_provider_event_error, observe_responses_sse_semantic_frame_typed_with_hook,
    AnthropicProviderSseMaterializer, GeminiProviderSseMaterializer,
    OpenAiChatProviderSseMaterializer, RelayProviderSseError, RelayProviderSseObservation,
    ResponsesProviderSseMaterializer,
};
use routecodex_v3_protocol_ir::sse_trees::openai_chat_sse_tree::{
    V3OpenAiChatSseHookInput, V3OpenAiChatSseSemanticHook, V3OpenAiChatSseSemanticObject,
    V3OpenAiChatSseTreeError,
};
use routecodex_v3_protocol_ir::sse_trees::responses_sse_tree::{
    V3ResponsesSseContentRewrite, V3ResponsesSseHookInput, V3ResponsesSseOutputItemKind,
    V3ResponsesSseReducerState, V3ResponsesSseSemanticHook, V3ResponsesSseSemanticObject,
    V3ResponsesSseTreeError,
};
use routecodex_v3_protocol_ir::SseObservationErrorSink;
use routecodex_v3_sse::{
    build_v3_sse_transport_in_01_raw_chunk, SseIncrementalDecoder, SseTransportLimits,
};
use serde_json::{json, Value};
use std::cell::RefCell;

#[derive(Default)]
struct TestObservation {
    typed_object_types: RefCell<Vec<String>>,
    provider_events: RefCell<Vec<Value>>,
    response_drops: RefCell<Vec<V3ProjectionDropRecord>>,
}

impl SseObservationErrorSink for TestObservation {
    fn record_observation_error(&self, _message: &str) -> Result<(), String> {
        Ok(())
    }
}

impl RelayProviderSseObservation for TestObservation {
    fn record_typed_object_type(&self, protocol: &str, object_type: &str) -> Result<(), String> {
        self.typed_object_types
            .borrow_mut()
            .push(format!("{protocol}:{object_type}"));
        Ok(())
    }

    fn record_provider_event_json(&self, event: &Value) -> Result<(), String> {
        self.provider_events.borrow_mut().push(event.clone());
        Ok(())
    }

    fn record_response_drops(&self, records: &mut [V3ProjectionDropRecord]) {
        self.response_drops.borrow_mut().extend_from_slice(records);
    }
}

#[derive(Default)]
struct NoHooks;

impl V3ResponsesSseSemanticHook for NoHooks {
    fn notify(&mut self, _input: &V3ResponsesSseHookInput<'_>) -> Result<(), String> {
        Ok(())
    }

    fn rewrite(
        &mut self,
        _semantic: &mut V3ResponsesSseSemanticObject,
    ) -> Result<(), V3ResponsesSseTreeError> {
        Ok(())
    }
}

impl V3OpenAiChatSseSemanticHook for NoHooks {
    fn notify(&mut self, _input: &V3OpenAiChatSseHookInput<'_>) -> Result<(), String> {
        Ok(())
    }

    fn rewrite(
        &mut self,
        _semantic: &mut V3OpenAiChatSseSemanticObject,
    ) -> Result<(), V3OpenAiChatSseTreeError> {
        Ok(())
    }
}

struct RewriteMessageHook;

impl V3ResponsesSseSemanticHook for RewriteMessageHook {
    fn notify(&mut self, _input: &V3ResponsesSseHookInput<'_>) -> Result<(), String> {
        Ok(())
    }

    fn rewrite(
        &mut self,
        semantic: &mut V3ResponsesSseSemanticObject,
    ) -> Result<(), V3ResponsesSseTreeError> {
        if semantic.item == Some(V3ResponsesSseOutputItemKind::Message) {
            semantic.rewrite_item_content(V3ResponsesSseContentRewrite::Text(
                "hook rewrite".to_owned(),
            ))?;
        }
        Ok(())
    }
}

fn decode_frames(chunks: &[&str]) -> Vec<routecodex_v3_sse::SseTransportIn03ValidatedFrameStream> {
    let mut decoder = SseIncrementalDecoder::new(SseTransportLimits::default());
    let mut frames = Vec::new();
    for chunk in chunks {
        frames.extend(
            decoder
                .push(build_v3_sse_transport_in_01_raw_chunk(chunk.as_bytes()))
                .expect("SSE framing must succeed"),
        );
    }
    frames
}

#[test]
fn responses_materializer_builds_terminal_response_and_records_observation() {
    let observation = TestObservation::default();
    let frames = decode_frames(&[
        "data: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_1\",\"status\":\"in_progress\"}}\n\n",
        "data: {\"type\":\"response.output_text.delta\",\"output_index\":0,\"content_index\":0,\"delta\":\"hel\"}\n\n",
        "data: {\"type\":\"response.output_text.delta\",\"output_index\":0,\"content_index\":0,\"delta\":\"lo\"}\n\n",
        "data: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_1\",\"status\":\"completed\",\"output\":[{\"type\":\"message\",\"id\":\"msg_1\",\"role\":\"assistant\",\"content\":[{\"type\":\"output_text\",\"text\":\"hello\"}]}],\"usage\":{\"input_tokens\":3,\"output_tokens\":2}}}\n\n",
    ]);
    let mut materializer = ResponsesProviderSseMaterializer::new();
    let mut hook = NoHooks;
    let mut terminal = None;
    for frame in &frames {
        if let Some(response) = materializer
            .push_frame(frame, Some(&observation), &mut hook)
            .expect("responses frame")
        {
            terminal = Some(response);
            break;
        }
    }
    let terminal = terminal.expect("response.completed must materialize");
    assert_eq!(terminal["id"], json!("resp_1"));
    assert_eq!(terminal["status"], json!("completed"));
    assert_eq!(terminal["usage"]["total_tokens"], json!(5));
    assert_eq!(terminal["output"][0]["content"][0]["text"], json!("hello"));
    assert!(!observation.provider_events.borrow().is_empty());
}

#[test]
fn responses_materializer_hook_rewrite_happens_before_reducer_projection() {
    let observation = TestObservation::default();
    let frame = &decode_frames(&[
        "event: response.output_item.done\ndata: {\"type\":\"response.output_item.done\",\"output_index\":0,\"item\":{\"type\":\"message\",\"id\":\"msg_relay_1\",\"content\":[{\"type\":\"output_text\",\"text\":\"before\"}]}}\n\n",
    ])[0];
    let mut reducer = V3ResponsesSseReducerState::default();
    let mut hook = RewriteMessageHook;
    observe_responses_sse_semantic_frame_typed_with_hook(
        frame,
        Some(&observation),
        &mut reducer,
        &mut hook,
    )
    .expect("hook rewrite must be accepted");
    assert_eq!(reducer.items.len(), 1);
    assert_eq!(
        reducer.items[0].item().to_normalized_value()["content"][0]["text"],
        json!("hook rewrite")
    );
}

#[test]
fn responses_unknown_output_item_is_dropped_with_observer_record() {
    let observation = TestObservation::default();
    let frame = &decode_frames(&[
        "data: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"type\":\"unknown_item\"}}\n\n",
    ])[0];
    let mut reducer = V3ResponsesSseReducerState::default();
    let mut hook = NoHooks;
    let result = observe_responses_sse_semantic_frame_typed_with_hook(
        frame,
        Some(&observation),
        &mut reducer,
        &mut hook,
    )
    .expect("unknown output item is dropped");
    assert!(result.is_none());
    assert_eq!(observation.response_drops.borrow().len(), 1);
    assert_eq!(
        observation.response_drops.borrow()[0].reason,
        "unregistered_output_item_ignored"
    );
}

#[test]
fn responses_typed_event_preserves_incomplete_and_error_semantics() {
    let mut reducer = V3ResponsesSseReducerState::default();
    let terminal = apply_relay_responses_typed_event(
        &json!({
            "type": "response.incomplete",
            "response": {
                "id": "resp_incomplete_1",
                "status": "incomplete",
                "incomplete_details": {"reason": "max_output_tokens"},
                "usage": {"input_tokens": 10, "output_tokens": 5}
            }
        }),
        &mut reducer,
        &[],
        None,
    )
    .expect("incomplete is terminal")
    .expect("incomplete response");
    assert_eq!(terminal["status"], json!("incomplete"));
    assert_eq!(
        terminal["incomplete_details"]["reason"],
        json!("max_output_tokens")
    );
    assert_eq!(terminal["usage"]["total_tokens"], json!(15));

    let mut reducer = V3ResponsesSseReducerState::default();
    let error = apply_relay_responses_typed_event(
        &json!({
            "type": "response.failed",
            "response": {
                "id": "resp_failed_limit",
                "status": "failed",
                "error": {"code": "gateway_concurrency_limit", "message": "limit exceeded"}
            }
        }),
        &mut reducer,
        &[],
        None,
    )
    .expect_err("failed response must error");
    assert!(matches!(
        error,
        RelayProviderSseError::ProviderEventFailed {
            code: Some(ref code),
            message: Some(ref message),
        } if code == "gateway_concurrency_limit" && message == "limit exceeded"
    ));
}

#[test]
fn responses_terminal_response_defaults_usage_and_output_text() {
    let mut reducer = V3ResponsesSseReducerState::default();
    let terminal = build_relay_responses_terminal_response(
        &json!({"type": "response.completed", "response": {"id": "resp_no_usage"}}),
        &reducer,
        &[],
    )
    .expect("terminal response");
    assert_eq!(terminal["usage"]["input_tokens"], json!(0));
    assert_eq!(terminal["usage"]["output_tokens"], json!(0));
    assert_eq!(terminal["usage"]["total_tokens"], json!(0));
    reducer.response_output_slots.clear();
}

#[test]
fn extract_provider_event_error_distinguishes_semantic_and_application_errors() {
    let semantic = extract_relay_provider_event_error(&json!({
        "error": {"type": "error", "code": "gateway_concurrency_limit", "message": "limited"}
    }))
    .expect("structured error");
    assert!(matches!(
        semantic,
        RelayProviderSseError::ProviderResponseSemanticFailure {
            status: 502,
            ref code,
            ref message,
        } if code == "gateway_concurrency_limit" && message == "limited"
    ));
    let application = extract_relay_provider_event_error(&json!({
        "error": {"type": "invalid_request_error", "message": "prompt is too long"}
    }))
    .expect("application error");
    assert!(matches!(
        application,
        RelayProviderSseError::ProviderApplicationEvent { ref code, ref message }
            if code == "invalid_request_error" && message == "prompt is too long"
    ));
}

#[test]
fn chat_materializer_preserves_content_terminal_usage_and_done() {
    let observation = TestObservation::default();
    let frames = decode_frames(&[
        "data: {\"id\":\"chatcmpl-1\",\"object\":\"chat.completion.chunk\",\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":\"hel\"},\"finish_reason\":null}]}\n\n",
        "data: {\"id\":\"chatcmpl-1\",\"object\":\"chat.completion.chunk\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"lo\"},\"finish_reason\":null}]}\n\n",
        "data: {\"id\":\"chatcmpl-1\",\"object\":\"chat.completion.chunk\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
        "data: [DONE]\n\n",
    ]);
    let mut materializer = OpenAiChatProviderSseMaterializer::new();
    let mut hook = NoHooks;
    for frame in &frames {
        let _ = materializer
            .push_frame(frame, Some(&observation), &mut hook)
            .expect("chat frame");
        if materializer.should_stop() {
            break;
        }
    }
    assert!(materializer.terminal_seen());
    let response = materializer.finish().expect("chat completion");
    let text = response["output"]
        .as_array()
        .and_then(|output| output.iter().find_map(|item| item.get("content")))
        .map(|content| content.to_string())
        .unwrap_or_else(|| response.to_string());
    assert!(text.contains("hello"), "{response}");
    assert!(!observation.provider_events.borrow().is_empty());
}

#[test]
fn chat_materializer_rejects_network_error_and_eof_without_terminal() {
    let frames = decode_frames(&[
        "data: {\"id\":\"chatcmpl-net\",\"object\":\"chat.completion.chunk\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"network_error\"}]}\n\n",
    ]);
    let mut materializer = OpenAiChatProviderSseMaterializer::new();
    let mut hook = NoHooks;
    let error = materializer
        .push_frame(&frames[0], None, &mut hook)
        .expect_err("network_error must fail");
    assert!(matches!(
        error,
        RelayProviderSseError::ProviderResponseSemanticFailure { status: 502, ref code, .. }
            if code == "network_error"
    ));

    let frames = decode_frames(&[
        "data: {\"id\":\"chatcmpl-partial\",\"object\":\"chat.completion.chunk\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"partial\"},\"finish_reason\":null}]}\n\n",
    ]);
    let mut materializer = OpenAiChatProviderSseMaterializer::new();
    for frame in &frames {
        materializer
            .push_frame(frame, None, &mut hook)
            .expect("partial frame");
    }
    let error = materializer
        .finish()
        .expect_err("EOF without terminal must fail");
    assert!(matches!(
        error,
        RelayProviderSseError::ProviderResponseEventCodec(ref message)
            if message.contains("EOF without a semantic terminal")
    ));
}

#[test]
fn anthropic_materializer_materializes_message_and_records_typed_events() {
    let observation = TestObservation::default();
    let frames = decode_frames(&[
        "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_1\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"MiniMax-M3\",\"content\":[],\"stop_reason\":null,\"usage\":{\"input_tokens\":11}}}\n\n",
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"hello\"}}\n\n",
        "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
        "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":5}}\n\n",
        "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n",
    ]);
    let mut materializer = AnthropicProviderSseMaterializer::new();
    let mut terminal = false;
    for frame in &frames {
        terminal = materializer
            .push_frame(frame, Some(&observation))
            .expect("anthropic frame");
        if terminal {
            break;
        }
    }
    assert!(terminal);
    let response = materializer
        .finish(
            Some(&observation),
            &V3AnthropicResponsesProjectionContext::default(),
        )
        .expect("anthropic projection");
    assert_eq!(response["status"], json!("completed"));
    assert_eq!(response["output"][0]["content"][0]["text"], json!("hello"));
    assert_eq!(response["usage"]["input_tokens"], json!(11));
    assert_eq!(response["usage"]["output_tokens"], json!(5));
    assert!(observation
        .typed_object_types
        .borrow()
        .iter()
        .any(|value| value == "anthropic:message_stop"));
}

#[test]
fn anthropic_materializer_rejects_missing_message_stop_and_duplicate_start() {
    let frames = decode_frames(&[
        "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_1\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"MiniMax-M3\",\"content\":[],\"stop_reason\":null,\"usage\":{\"input_tokens\":11}}}\n\n",
    ]);
    let mut materializer = AnthropicProviderSseMaterializer::new();
    materializer
        .push_frame(&frames[0], None)
        .expect("message_start");
    let error = materializer
        .finish(None, &V3AnthropicResponsesProjectionContext::default())
        .expect_err("missing message_stop must fail");
    assert!(matches!(
        error,
        RelayProviderSseError::ProviderResponseEventCodec(ref message)
            if message.contains("ended without message_stop")
    ));

    let frames = decode_frames(&[
        "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_1\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"MiniMax-M3\",\"content\":[],\"stop_reason\":null,\"usage\":{\"input_tokens\":11}}}\n\n",
        "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_2\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"MiniMax-M3\",\"content\":[],\"stop_reason\":null,\"usage\":{\"input_tokens\":11}}}\n\n",
    ]);
    let mut materializer = AnthropicProviderSseMaterializer::new();
    materializer
        .push_frame(&frames[0], None)
        .expect("first message_start");
    let error = materializer
        .push_frame(&frames[1], None)
        .expect_err("duplicate message_start mismatch must fail");
    assert!(matches!(
        error,
        RelayProviderSseError::ProviderResponseEventCodec(ref message)
            if message.contains("duplicate message_start with different id")
    ));
}

#[test]
fn gemini_materializer_accumulates_candidates_and_validates_terminal() {
    let observation = TestObservation::default();
    let frames = decode_frames(&[
        "data: {\"candidates\":[{\"index\":0,\"content\":{\"role\":\"model\",\"parts\":[{\"text\":\"hel\"}]}}],\"usageMetadata\":{\"promptTokenCount\":3,\"candidatesTokenCount\":1,\"totalTokenCount\":4}}\n\n",
        "data: {\"candidates\":[{\"index\":0,\"content\":{\"role\":\"model\",\"parts\":[{\"text\":\"lo\"}]},\"finishReason\":\"STOP\"}],\"usageMetadata\":{\"promptTokenCount\":3,\"candidatesTokenCount\":2,\"totalTokenCount\":5}}\n\n",
    ]);
    let mut materializer = GeminiProviderSseMaterializer::new();
    for frame in &frames {
        materializer
            .push_frame(frame, Some(&observation))
            .expect("gemini frame");
    }
    let response = materializer.finish().expect("gemini terminal");
    assert_eq!(
        response["candidates"][0]["content"]["parts"][0]["text"],
        json!("hel")
    );
    assert_eq!(
        response["candidates"][0]["content"]["parts"][1]["text"],
        json!("lo")
    );
    assert_eq!(response["candidates"][0]["finishReason"], json!("STOP"));
    assert_eq!(response["usageMetadata"]["totalTokenCount"], json!(5));
    assert_eq!(observation.provider_events.borrow().len(), 2);
}

#[test]
fn gemini_materializer_rejects_missing_terminal_and_error_event() {
    let frames = decode_frames(&[
        "data: {\"candidates\":[{\"index\":0,\"content\":{\"role\":\"model\",\"parts\":[{\"text\":\"partial\"}]}}]}\n\n",
    ]);
    let mut materializer = GeminiProviderSseMaterializer::new();
    materializer
        .push_frame(&frames[0], None)
        .expect("partial gemini frame");
    let error = materializer
        .finish()
        .expect_err("missing gemini terminal must fail");
    assert!(matches!(
        error,
        RelayProviderSseError::ProviderResponseEventCodec(_)
    ));

    let frames = decode_frames(&[
        "data: {\"error\":{\"code\":\"gateway_concurrency_limit\",\"message\":\"limited\"}}\n\n",
    ]);
    let mut materializer = GeminiProviderSseMaterializer::new();
    let error = materializer
        .push_frame(&frames[0], None)
        .expect_err("gemini error event must fail");
    assert!(matches!(
        error,
        RelayProviderSseError::ProviderResponseSemanticFailure { status: 502, ref code, .. }
            if code == "gateway_concurrency_limit"
    ));
}
