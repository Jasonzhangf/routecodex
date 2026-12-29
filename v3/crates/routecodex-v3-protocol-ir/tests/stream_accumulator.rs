use routecodex_v3_protocol_ir::{
    FinishReason, HookRegistry, Item, ProtocolId, ProtocolIrEngine, ProtocolRegistry,
    StreamAccumulator,
};

fn engine() -> (ProtocolRegistry, HookRegistry) {
    let hooks = HookRegistry::new();
    let registry = ProtocolRegistry::load_embedded(&hooks).expect("embedded tables must load");
    (registry, hooks)
}

#[test]
fn engine_decoded_chat_stream_folds_into_canonical_response() {
    let (registry, hooks) = engine();
    let engine = ProtocolIrEngine::new(&registry, &hooks);
    let mut accumulator = StreamAccumulator::new();
    for raw in [
        br#"{"id":"chatcmpl_1","model":"gpt-4.1","choices":[{"index":0,"delta":{"role":"assistant"},"finish_reason":null}]}"#.as_slice(),
        br#"{"id":"chatcmpl_1","model":"gpt-4.1","choices":[{"index":0,"delta":{"content":"hel"},"finish_reason":null}]}"#.as_slice(),
        br#"{"id":"chatcmpl_1","model":"gpt-4.1","choices":[{"index":0,"delta":{"content":"lo"},"finish_reason":null}]}"#.as_slice(),
        br#"{"id":"chatcmpl_1","model":"gpt-4.1","choices":[{"index":0,"delta":{},"finish_reason":"stop"}],"usage":{"prompt_tokens":3,"completion_tokens":4,"total_tokens":7}}"#.as_slice(),
    ] {
        let decoded = engine
            .decode_stream_event(ProtocolId::OpenaiChat, raw)
            .expect("decode chat stream event");
        accumulator
            .apply_canonical(decoded.value)
            .expect("accumulate decoded chat event");
    }
    let response = accumulator.finish().expect("finish canonical response");
    assert_eq!(response.id.as_deref(), Some("chatcmpl_1"));
    assert_eq!(response.model.as_deref(), Some("gpt-4.1"));
    assert_eq!(response.finish, Some(FinishReason::Stop));
    assert_eq!(
        response.usage.as_ref().and_then(|usage| usage.total_tokens),
        Some(7)
    );
    assert_eq!(response.items.len(), 1);
    match &response.items[0] {
        Item::Message(message) => {
            assert_eq!(message.content[0].text.as_deref(), Some("hello"));
        }
        other => panic!("expected message item, got {other:?}"),
    }
}

#[test]
fn engine_decoded_responses_item_and_delta_fold_into_canonical_response() {
    let (registry, hooks) = engine();
    let engine = ProtocolIrEngine::new(&registry, &hooks);
    let mut accumulator = StreamAccumulator::new();
    for raw in [
        br#"{"type":"response.output_item.added","output_index":0,"item":{"type":"message","role":"assistant","content":[]}}"#.as_slice(),
        br#"{"type":"response.output_text.delta","output_index":0,"content_index":0,"delta":"ok"}"#.as_slice(),
        br#"{"type":"response.output_item.done","output_index":0,"item":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"ok"}]}}"#.as_slice(),
        br#"{"type":"response.completed","response":{"id":"resp_1","status":"completed","output":[],"usage":{"input_tokens":2,"output_tokens":1,"total_tokens":3}}}"#.as_slice(),
    ] {
        let decoded = engine
            .decode_stream_event(ProtocolId::Responses, raw)
            .expect("decode responses stream event");
        accumulator
            .apply_canonical(decoded.value)
            .expect("accumulate decoded responses event");
    }
    let response = accumulator.finish().expect("finish canonical response");
    assert_eq!(response.id.as_deref(), Some("resp_1"));
    assert_eq!(
        response.usage.as_ref().and_then(|usage| usage.total_tokens),
        Some(3)
    );
    assert_eq!(response.items.len(), 1);
    match &response.items[0] {
        Item::Message(message) => {
            assert_eq!(message.content[0].text.as_deref(), Some("ok"));
        }
        other => panic!("expected message item, got {other:?}"),
    }
}
