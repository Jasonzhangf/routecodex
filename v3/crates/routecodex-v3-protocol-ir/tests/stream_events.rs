use routecodex_v3_protocol_ir::{
    CanonicalStreamEvent, DiagnosticKind, Extensions, FinishReason, HookRegistry, Item, ProtocolId,
    ProtocolIrEngine, ProtocolRegistry, ResponseStatus, StreamEvent,
};
use serde_json::Value;

fn engine_parts() -> (ProtocolRegistry, HookRegistry) {
    let hooks = HookRegistry::new();
    let registry = ProtocolRegistry::load_embedded(&hooks).expect("embedded tables must load");
    (registry, hooks)
}

fn parse_value(bytes: &[u8]) -> Value {
    serde_json::from_slice(bytes).expect("encoded JSON value")
}

fn assert_zero_copy(stats: &routecodex_v3_protocol_ir::EngineStats) {
    assert_eq!(stats.raw_value_clones, 0);
    assert_eq!(stats.deep_value_copies, 0);
}

#[test]
fn chat_stream_events_decode_encode_and_preserve_unknown_fields() {
    let (registry, hooks) = engine_parts();
    let engine = ProtocolIrEngine::new(&registry, &hooks);

    let started = engine
        .decode_stream_event(
            ProtocolId::OpenaiChat,
            br#"{"id":"chatcmpl_1","object":"chat.completion.chunk","created":1,"model":"gpt-4.1","system_fingerprint":"fp_1","choices":[{"index":0,"delta":{"role":"assistant"},"finish_reason":null}]}"#,
        )
        .expect("decode chat response_started");
    assert_zero_copy(&started.stats);
    match &started.value.event {
        StreamEvent::ResponseStarted { id, model } => {
            assert_eq!(id.as_deref(), Some("chatcmpl_1"));
            assert_eq!(model.as_deref(), Some("gpt-4.1"));
        }
        other => panic!("expected response_started, got {other:?}"),
    }
    assert!(started.value.extensions.get("system_fingerprint").is_some());
    let encoded = engine
        .encode_stream_event(ProtocolId::OpenaiChat, started.value)
        .expect("encode chat response_started");
    assert_zero_copy(&encoded.stats);
    let encoded_json = parse_value(&encoded.to_bytes().expect("encoded bytes"));
    assert_eq!(encoded_json["system_fingerprint"], "fp_1");

    let text = engine
        .decode_stream_event(
            ProtocolId::OpenaiChat,
            br#"{"id":"chatcmpl_1","model":"gpt-4.1","choices":[{"index":0,"delta":{"content":"hi"},"finish_reason":null}]}"#,
        )
        .expect("decode chat content delta");
    assert_zero_copy(&text.stats);
    assert!(matches!(
        text.value.event,
        StreamEvent::ContentDelta {
            index: 0,
            part_index: 0,
            ref delta
        } if delta == "hi"
    ));

    let reasoning = engine
        .decode_stream_event(
            ProtocolId::OpenaiChat,
            br#"{"id":"chatcmpl_1","model":"gpt-4.1","choices":[{"index":0,"delta":{"reasoning_content":"think"},"finish_reason":null}]}"#,
        )
        .expect("decode chat reasoning delta");
    assert!(matches!(
        reasoning.value.event,
        StreamEvent::ReasoningDelta { index: 0, ref delta } if delta == "think"
    ));

    let tool = engine
        .decode_stream_event(
            ProtocolId::OpenaiChat,
            br#"{"id":"chatcmpl_1","model":"gpt-4.1","choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"id":"call_1","function":{"name":"lookup","arguments":"{\"q\":"}}]},"finish_reason":null}]}"#,
        )
        .expect("decode chat tool call delta");
    match &tool.value.event {
        StreamEvent::ToolCallDelta {
            index,
            call_id,
            name,
            arguments_delta,
        } => {
            assert_eq!(*index, 0);
            assert_eq!(call_id.as_deref(), Some("call_1"));
            assert_eq!(name.as_deref(), Some("lookup"));
            assert_eq!(arguments_delta, "{\"q\":");
        }
        other => panic!("expected tool_call_delta, got {other:?}"),
    }

    let completed = engine
        .decode_stream_event(
            ProtocolId::OpenaiChat,
            br#"{"id":"chatcmpl_1","model":"gpt-4.1","choices":[{"index":0,"delta":{},"finish_reason":"stop"}],"usage":{"prompt_tokens":3,"completion_tokens":4,"total_tokens":7}}"#,
        )
        .expect("decode chat response_completed");
    match &completed.value.event {
        StreamEvent::ResponseCompleted { response } => {
            assert_eq!(response.id.as_deref(), Some("chatcmpl_1"));
            assert_eq!(response.model.as_deref(), Some("gpt-4.1"));
            assert_eq!(response.finish, Some(FinishReason::Stop));
            let usage = response.usage.as_ref().expect("usage");
            assert_eq!(usage.input_tokens, Some(3));
            assert_eq!(usage.output_tokens, Some(4));
            assert_eq!(usage.total_tokens, Some(7));
        }
        other => panic!("expected response_completed, got {other:?}"),
    }
    let encoded = engine
        .encode_stream_event(ProtocolId::OpenaiChat, completed.value)
        .expect("encode chat completed");
    assert_zero_copy(&encoded.stats);
    let encoded_json = parse_value(&encoded.to_bytes().expect("encoded bytes"));
    assert_eq!(encoded_json["usage"]["total_tokens"], 7);
    assert_eq!(encoded_json["choices"][0]["finish_reason"], "stop");

    let dropped = engine
        .encode_stream_event(
            ProtocolId::OpenaiChat,
            CanonicalStreamEvent {
                event: StreamEvent::ContentDelta {
                    index: 0,
                    part_index: 2,
                    delta: "x".to_owned(),
                },
                extensions: Extensions::new(),
            },
        )
        .expect("encode chat delta with unmapped part_index");
    assert!(dropped.diagnostics.iter().any(|diagnostic| {
        diagnostic.field == "part_index" && diagnostic.kind == DiagnosticKind::DroppedOnEncode
    }));
}

#[test]
fn responses_stream_events_decode_encode_nested_response_and_fallback() {
    let (registry, hooks) = engine_parts();
    let engine = ProtocolIrEngine::new(&registry, &hooks);

    let delta = engine
        .decode_stream_event(
            ProtocolId::Responses,
            br#"{"type":"response.output_text.delta","sequence_number":2,"output_index":1,"content_index":0,"delta":"hello","custom":"keep"}"#,
        )
        .expect("decode responses text delta");
    assert_zero_copy(&delta.stats);
    assert!(matches!(
        delta.value.event,
        StreamEvent::ContentDelta {
            index: 1,
            part_index: 0,
            ref delta
        } if delta == "hello"
    ));
    assert!(delta.value.extensions.get("custom").is_some());
    let encoded = engine
        .encode_stream_event(ProtocolId::Responses, delta.value)
        .expect("encode responses text delta");
    let encoded_json = parse_value(&encoded.to_bytes().expect("encoded bytes"));
    assert_eq!(encoded_json["type"], "response.output_text.delta");
    assert_eq!(encoded_json["delta"], "hello");
    assert_eq!(encoded_json["custom"], "keep");

    let item = engine
        .decode_stream_event(
            ProtocolId::Responses,
            br#"{"type":"response.output_item.added","output_index":0,"item":{"type":"message","role":"assistant","content":[]}}"#,
        )
        .expect("decode responses item added");
    match &item.value.event {
        StreamEvent::ItemAdded {
            index,
            item: Item::Message(message),
        } => {
            assert_eq!(*index, 0);
            assert_eq!(message.role.as_ir_name(), "assistant");
            assert!(message.content.is_empty());
        }
        other => panic!("expected typed message item_added, got {other:?}"),
    }
    let encoded = engine
        .encode_stream_event(ProtocolId::Responses, item.value)
        .expect("encode responses item added");
    let encoded_json = parse_value(&encoded.to_bytes().expect("encoded bytes"));
    assert_eq!(encoded_json["type"], "response.output_item.added");
    assert_eq!(encoded_json["item"]["type"], "message");
    assert_eq!(encoded_json["item"]["role"], "assistant");

    let tool_item = engine
        .decode_stream_event(
            ProtocolId::Responses,
            br#"{"type":"response.output_item.added","output_index":1,"item":{"type":"function_call","call_id":"call_1","name":"lookup","arguments":"{\"q\":\"x\"}"}}"#,
        )
        .expect("decode responses function call item");
    match &tool_item.value.event {
        StreamEvent::ItemAdded {
            item: Item::ToolCall(call),
            ..
        } => {
            assert_eq!(call.id, "call_1");
            assert_eq!(call.name, "lookup");
            assert_eq!(
                call.arguments
                    .as_ref()
                    .and_then(|arguments| serde_json::from_str::<String>(arguments.get()).ok())
                    .as_deref(),
                Some("{\"q\":\"x\"}")
            );
        }
        other => panic!("expected typed tool_call item_added, got {other:?}"),
    }

    let tool_result = engine
        .decode_stream_event(
            ProtocolId::Responses,
            br#"{"type":"response.output_item.done","output_index":2,"item":{"type":"function_call_output","call_id":"call_1","output":"ok"}}"#,
        )
        .expect("decode responses function call output");
    match &tool_result.value.event {
        StreamEvent::ItemDone {
            item: Some(Item::ToolResult(result)),
            ..
        } => {
            assert_eq!(result.call_id, "call_1");
            assert_eq!(result.content.len(), 1);
            assert_eq!(result.content[0].text.as_deref(), Some("ok"));
        }
        other => panic!("expected typed tool_result item_done, got {other:?}"),
    }

    let reasoning = engine
        .decode_stream_event(
            ProtocolId::Responses,
            br#"{"type":"response.output_item.done","output_index":3,"item":{"type":"reasoning","id":"rs_1","summary":[{"type":"summary_text","text":"because"}]}}"#,
        )
        .expect("decode responses reasoning item");
    match &reasoning.value.event {
        StreamEvent::ItemDone {
            item: Some(Item::Reasoning(reasoning)),
            ..
        } => {
            assert_eq!(reasoning.id.as_deref(), Some("rs_1"));
            assert_eq!(reasoning.summary, vec!["because".to_owned()]);
        }
        other => panic!("expected typed reasoning item_done, got {other:?}"),
    }

    let unknown_item = engine
        .decode_stream_event(
            ProtocolId::Responses,
            br#"{"type":"response.output_item.added","output_index":4,"item":{"type":"web_search_call","id":"ws_1"}}"#,
        )
        .expect("decode unknown responses item");
    match &unknown_item.value.event {
        StreamEvent::ItemAdded {
            item: Item::Opaque { kind, .. },
            ..
        } => assert_eq!(kind, "web_search_call"),
        other => panic!("expected opaque item_added, got {other:?}"),
    }

    let completed = engine
        .decode_stream_event(
            ProtocolId::Responses,
            br#"{"type":"response.completed","sequence_number":9,"response":{"id":"resp_1","model":"gpt-5","status":"completed","output":[],"usage":{"input_tokens":1,"output_tokens":2,"total_tokens":3},"unknown_response_field":"keep"}}"#,
        )
        .expect("decode responses completed");
    match &completed.value.event {
        StreamEvent::ResponseCompleted { response } => {
            assert_eq!(response.id.as_deref(), Some("resp_1"));
            assert_eq!(response.status, ResponseStatus::Completed);
            assert_eq!(
                response.usage.as_ref().and_then(|usage| usage.total_tokens),
                Some(3)
            );
            assert!(response.extensions.get("unknown_response_field").is_some());
        }
        other => panic!("expected response_completed, got {other:?}"),
    }
    let encoded = engine
        .encode_stream_event(ProtocolId::Responses, completed.value)
        .expect("encode responses completed");
    assert_zero_copy(&encoded.stats);
    let encoded_json = parse_value(&encoded.to_bytes().expect("encoded bytes"));
    assert_eq!(encoded_json["type"], "response.completed");
    assert_eq!(encoded_json["response"]["unknown_response_field"], "keep");

    let fallback = engine
        .decode_stream_event(
            ProtocolId::Responses,
            br#"{"type":"response.content_part.added","part":{"type":"output_text","text":"hi"}}"#,
        )
        .expect("unknown responses event preserved as extension");
    match &fallback.value.event {
        StreamEvent::Extension { kind, payload } => {
            assert_eq!(kind, "response.content_part.added");
            assert!(payload.get().contains("output_text"));
        }
        other => panic!("expected extension, got {other:?}"),
    }
    let encoded = engine
        .encode_stream_event(ProtocolId::Responses, fallback.value)
        .expect("encode extension fallback");
    let encoded_json = parse_value(&encoded.to_bytes().expect("encoded bytes"));
    assert_eq!(encoded_json["type"], "response.content_part.added");
}

#[test]
fn anthropic_stream_events_decode_encode_text_thinking_tool_and_error() {
    let (registry, hooks) = engine_parts();
    let engine = ProtocolIrEngine::new(&registry, &hooks);

    let started = engine
        .decode_stream_event(
            ProtocolId::Anthropic,
            br#"{"type":"message_start","message":{"id":"msg_1","type":"message","role":"assistant","model":"claude-sonnet","content":[],"stop_reason":null,"usage":{"input_tokens":2,"output_tokens":0}}}"#,
        )
        .expect("decode anthropic message_start");
    match &started.value.event {
        StreamEvent::ResponseStarted { id, model } => {
            assert_eq!(id.as_deref(), Some("msg_1"));
            assert_eq!(model.as_deref(), Some("claude-sonnet"));
        }
        other => panic!("expected response_started, got {other:?}"),
    }

    let block = engine
        .decode_stream_event(
            ProtocolId::Anthropic,
            br#"{"type":"content_block_start","index":2,"content_block":{"type":"tool_use","id":"toolu_1","name":"lookup","input":{"q":"x"}}}"#,
        )
        .expect("decode anthropic content_block_start");
    match &block.value.event {
        StreamEvent::ItemAdded {
            index: 2,
            item: Item::ToolCall(call),
        } => {
            assert_eq!(call.id, "toolu_1");
            assert_eq!(call.name, "lookup");
            assert!(call
                .arguments
                .as_ref()
                .is_some_and(|arguments| arguments.get().contains("\"q\":\"x\"")));
        }
        other => panic!("expected typed tool_call item_added, got {other:?}"),
    }
    let encoded = engine
        .encode_stream_event(ProtocolId::Anthropic, block.value)
        .expect("encode anthropic content_block_start");
    let encoded_json = parse_value(&encoded.to_bytes().expect("encoded bytes"));
    assert_eq!(encoded_json["type"], "content_block_start");
    assert_eq!(encoded_json["content_block"]["type"], "tool_use");
    assert_eq!(encoded_json["content_block"]["id"], "toolu_1");

    let text = engine
        .decode_stream_event(
            ProtocolId::Anthropic,
            br#"{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"hello"}}"#,
        )
        .expect("decode anthropic text delta");
    assert!(matches!(
        text.value.event,
        StreamEvent::ContentDelta { index: 0, ref delta, .. } if delta == "hello"
    ));

    let thinking = engine
        .decode_stream_event(
            ProtocolId::Anthropic,
            br#"{"type":"content_block_delta","index":1,"delta":{"type":"thinking_delta","thinking":"hmm"}}"#,
        )
        .expect("decode anthropic thinking delta");
    assert!(matches!(
        thinking.value.event,
        StreamEvent::ReasoningDelta { index: 1, ref delta } if delta == "hmm"
    ));

    let tool = engine
        .decode_stream_event(
            ProtocolId::Anthropic,
            br#"{"type":"content_block_delta","index":2,"delta":{"type":"input_json_delta","partial_json":"{\"q\":\"x\"}"}}"#,
        )
        .expect("decode anthropic tool delta");
    match &tool.value.event {
        StreamEvent::ToolCallDelta {
            index,
            arguments_delta,
            ..
        } => {
            assert_eq!(*index, 2);
            assert_eq!(arguments_delta, "{\"q\":\"x\"}");
        }
        other => panic!("expected tool_call_delta, got {other:?}"),
    }

    let completed = engine
        .decode_stream_event(
            ProtocolId::Anthropic,
            br#"{"type":"message_delta","delta":{"stop_reason":"end_turn","stop_sequence":null},"usage":{"output_tokens":5}}"#,
        )
        .expect("decode anthropic message_delta");
    match &completed.value.event {
        StreamEvent::ResponseCompleted { response } => {
            assert_eq!(response.finish, Some(FinishReason::Stop));
            assert_eq!(
                response
                    .usage
                    .as_ref()
                    .and_then(|usage| usage.output_tokens),
                Some(5)
            );
        }
        other => panic!("expected response_completed, got {other:?}"),
    }
    let encoded = engine
        .encode_stream_event(ProtocolId::Anthropic, completed.value)
        .expect("encode anthropic message_delta");
    let encoded_json = parse_value(&encoded.to_bytes().expect("encoded bytes"));
    assert_eq!(encoded_json["type"], "message_delta");
    assert_eq!(encoded_json["delta"]["stop_reason"], "end_turn");

    let error = engine
        .decode_stream_event(
            ProtocolId::Anthropic,
            br#"{"type":"error","error":{"type":"overloaded_error","message":"busy"}}"#,
        )
        .expect("decode anthropic error");
    match &error.value.event {
        StreamEvent::Error {
            code,
            message,
            error_type,
        } => {
            assert_eq!(code.as_deref(), Some("overloaded_error"));
            assert_eq!(message, "busy");
            assert_eq!(error_type.as_deref(), Some("overloaded_error"));
        }
        other => panic!("expected error, got {other:?}"),
    }
    let encoded = engine
        .encode_stream_event(ProtocolId::Anthropic, error.value)
        .expect("encode anthropic error");
    let encoded_json = parse_value(&encoded.to_bytes().expect("encoded bytes"));
    assert_eq!(encoded_json["error"]["type"], "overloaded_error");

    let stop = engine
        .decode_stream_event(ProtocolId::Anthropic, br#"{"type":"message_stop"}"#)
        .expect("message_stop is preserved as extension");
    assert!(matches!(
        stop.value.event,
        StreamEvent::Extension { ref kind, .. } if kind == "message_stop"
    ));
}

#[test]
fn gemini_stream_events_decode_encode_text_thinking_tool_and_finish() {
    let (registry, hooks) = engine_parts();
    let engine = ProtocolIrEngine::new(&registry, &hooks);

    let text = engine
        .decode_stream_event(
            ProtocolId::Gemini,
            br#"{"responseId":"r_1","modelVersion":"gemini-2.5-pro","candidates":[{"index":0,"content":{"role":"model","parts":[{"text":"hello"}]}}]}"#,
        )
        .expect("decode gemini text delta");
    assert_zero_copy(&text.stats);
    assert!(matches!(
        text.value.event,
        StreamEvent::ContentDelta { index: 0, ref delta, .. } if delta == "hello"
    ));

    let encoded = engine
        .encode_stream_event(ProtocolId::Gemini, text.value)
        .expect("encode gemini text delta");
    let encoded_json = parse_value(&encoded.to_bytes().expect("encoded bytes"));
    assert_eq!(
        encoded_json["candidates"][0]["content"]["parts"][0]["text"],
        "hello"
    );
    assert_eq!(encoded_json["candidates"][0]["content"]["role"], "model");

    let thinking = engine
        .decode_stream_event(
            ProtocolId::Gemini,
            br#"{"candidates":[{"index":0,"content":{"role":"model","parts":[{"text":"hmm","thought":true}]}}]}"#,
        )
        .expect("decode gemini thinking delta");
    assert!(matches!(
        thinking.value.event,
        StreamEvent::ReasoningDelta { index: 0, ref delta } if delta == "hmm"
    ));

    let tool = engine
        .decode_stream_event(
            ProtocolId::Gemini,
            br#"{"candidates":[{"index":0,"content":{"role":"model","parts":[{"functionCall":{"id":"call_1","name":"lookup","args":{"q":"x"}}}]}}]}"#,
        )
        .expect("decode gemini function call delta");
    match &tool.value.event {
        StreamEvent::ToolCallDelta {
            call_id,
            name,
            arguments_delta,
            ..
        } => {
            assert_eq!(call_id.as_deref(), Some("call_1"));
            assert_eq!(name.as_deref(), Some("lookup"));
            let args: Value = serde_json::from_str(arguments_delta).expect("args JSON text");
            assert_eq!(args["q"], "x");
        }
        other => panic!("expected tool_call_delta, got {other:?}"),
    }
    let encoded = engine
        .encode_stream_event(ProtocolId::Gemini, tool.value)
        .expect("encode gemini function call delta");
    let encoded_json = parse_value(&encoded.to_bytes().expect("encoded bytes"));
    assert_eq!(
        encoded_json["candidates"][0]["content"]["parts"][0]["functionCall"]["args"]["q"],
        "x"
    );

    let completed = engine
        .decode_stream_event(
            ProtocolId::Gemini,
            br#"{"responseId":"r_1","modelVersion":"gemini-2.5-pro","candidates":[{"index":0,"finishReason":"STOP"}],"usageMetadata":{"promptTokenCount":3,"candidatesTokenCount":4,"totalTokenCount":7}}"#,
        )
        .expect("decode gemini response_completed");
    match &completed.value.event {
        StreamEvent::ResponseCompleted { response } => {
            assert_eq!(response.id.as_deref(), Some("r_1"));
            assert_eq!(response.model.as_deref(), Some("gemini-2.5-pro"));
            assert_eq!(response.finish, Some(FinishReason::Stop));
            assert_eq!(
                response.usage.as_ref().and_then(|usage| usage.total_tokens),
                Some(7)
            );
        }
        other => panic!("expected response_completed, got {other:?}"),
    }
    let encoded = engine
        .encode_stream_event(ProtocolId::Gemini, completed.value)
        .expect("encode gemini response_completed");
    let encoded_json = parse_value(&encoded.to_bytes().expect("encoded bytes"));
    assert_eq!(encoded_json["candidates"][0]["finishReason"], "STOP");
    assert_eq!(encoded_json["usageMetadata"]["totalTokenCount"], 7);
}

#[test]
fn stream_event_roundtrip_is_stable_across_decode_encode_decode() {
    let (registry, hooks) = engine_parts();
    let engine = ProtocolIrEngine::new(&registry, &hooks);
    let cases = [
        (
            ProtocolId::OpenaiChat,
            r#"{"id":"chatcmpl_1","model":"gpt-4.1","choices":[{"index":0,"delta":{"content":"a"},"finish_reason":null}]}"#,
        ),
        (
            ProtocolId::Anthropic,
            r#"{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"a"}}"#,
        ),
        (
            ProtocolId::Gemini,
            r#"{"candidates":[{"index":0,"content":{"role":"model","parts":[{"text":"a"}]}}]}"#,
        ),
    ];
    for (protocol, input) in cases {
        let first = engine
            .decode_stream_event(protocol, input.as_bytes())
            .expect("first decode");
        let first_summary = stream_event_summary(&first.value);
        let encoded = engine
            .encode_stream_event(protocol, first.value)
            .expect("encode");
        let second = engine
            .decode_stream_event(protocol, &encoded.to_bytes().expect("bytes"))
            .expect("second decode");
        assert_eq!(
            first_summary,
            stream_event_summary(&second.value),
            "roundtrip semantic mismatch for {protocol}"
        );
    }
}

fn stream_event_summary(event: &CanonicalStreamEvent) -> String {
    match &event.event {
        StreamEvent::ResponseStarted { id, model } => format!("start:{id:?}:{model:?}"),
        StreamEvent::ContentDelta {
            index,
            part_index,
            delta,
        } => format!("text:{index}:{part_index}:{delta}"),
        StreamEvent::ReasoningDelta { index, delta } => format!("reasoning:{index}:{delta}"),
        StreamEvent::ToolCallDelta {
            index,
            call_id,
            name,
            arguments_delta,
        } => format!("tool:{index}:{call_id:?}:{name:?}:{arguments_delta}"),
        StreamEvent::Usage { usage } => format!("usage:{:?}", usage.input_tokens),
        StreamEvent::ResponseCompleted { response } => {
            format!("completed:{:?}:{:?}", response.id, response.finish)
        }
        StreamEvent::ItemAdded { index, .. } => format!("item_added:{index}"),
        StreamEvent::ItemDone { index, .. } => format!("item_done:{index}"),
        StreamEvent::Error { code, message, .. } => format!("error:{code:?}:{message}"),
        StreamEvent::Extension { kind, .. } => format!("extension:{kind}"),
    }
}
