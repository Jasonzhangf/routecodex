use routecodex_v3_protocol_ir::sse_trees::relay_sse::RelaySseMainchain;
use routecodex_v3_protocol_ir::types::ProtocolId;
use serde_json::{json, Value};

fn push_all(chain: &mut RelaySseMainchain, events: &[Value]) -> Vec<Value> {
    let mut output = Vec::new();
    for event in events {
        output.extend(
            chain
                .push_provider_event(event)
                .expect("provider event projects"),
        );
    }
    output
}

#[test]
fn anthropic_provider_projects_chat_stream_with_minimax_usage() {
    let mut chain = RelaySseMainchain::new(ProtocolId::Anthropic, ProtocolId::OpenaiChat);
    let events = vec![
        json!({"type":"message_start","message":{"id":"msg_1","type":"message","role":"assistant","model":"MiniMax-M3","content":[],"usage":{"input_tokens":0,"output_tokens":0,"service_tier":"standard"}}}),
        json!({"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}),
        json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"answer"}}),
        json!({"type":"content_block_stop","index":0}),
        json!({"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"input_tokens":37,"output_tokens":10,"cache_read_input_tokens":128,"service_tier":"standard"}}),
        json!({"type":"message_stop"}),
    ];
    let frames = push_all(&mut chain, &events);
    assert!(chain.finish().expect("terminal stream finishes").is_empty());

    assert_eq!(frames[0]["choices"][0]["delta"]["role"], "assistant");
    assert_eq!(frames[0]["id"], "msg_1");
    assert_eq!(frames[0]["object"], "chat.completion.chunk");
    assert_eq!(frames[1]["choices"][0]["delta"]["content"], "answer");
    let finish = frames
        .iter()
        .find(|frame| frame["choices"][0]["finish_reason"] == "stop")
        .expect("finish chunk");
    assert_eq!(finish["choices"][0]["delta"], json!({}));
    let usage = frames
        .iter()
        .find(|frame| frame.get("usage").is_some())
        .expect("usage chunk");
    assert_eq!(usage["choices"], json!([]));
    assert_eq!(usage["usage"]["prompt_tokens"], 165);
    assert_eq!(
        usage["usage"]["prompt_tokens_details"]["cached_tokens"],
        128
    );
    assert_eq!(usage["usage"]["completion_tokens"], 10);
    assert_eq!(usage["usage"]["total_tokens"], 175);
}

#[test]
fn anthropic_provider_projects_thinking_and_tool_calls() {
    let mut chain = RelaySseMainchain::new(ProtocolId::Anthropic, ProtocolId::OpenaiChat);
    let events = vec![
        json!({"type":"message_start","message":{"id":"msg_2","type":"message","role":"assistant","model":"claude","content":[]}}),
        json!({"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":""}}),
        json!({"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"plan"}}),
        json!({"type":"content_block_stop","index":0}),
        json!({"type":"content_block_start","index":1,"content_block":{"type":"tool_use","id":"toolu_1","name":"lookup","input":{}}}),
        json!({"type":"content_block_delta","index":1,"delta":{"type":"input_json_delta","partial_json":"{\"q\":\"x\"}"}}),
        json!({"type":"content_block_stop","index":1}),
        json!({"type":"message_delta","delta":{"stop_reason":"tool_use"},"usage":{"output_tokens":3}}),
        json!({"type":"message_stop"}),
    ];
    let frames = push_all(&mut chain, &events);
    chain.finish().expect("terminal stream finishes");

    assert!(frames
        .iter()
        .any(|frame| { frame["choices"][0]["delta"]["reasoning_content"] == "plan" }));
    let tool_meta = frames
        .iter()
        .find(|frame| frame.pointer("/choices/0/delta/tool_calls/0/id").is_some())
        .expect("tool call metadata chunk");
    assert_eq!(
        tool_meta["choices"][0]["delta"]["tool_calls"][0]["type"],
        "function"
    );
    assert_eq!(
        tool_meta["choices"][0]["delta"]["tool_calls"][0]["function"]["name"],
        "lookup"
    );
    let args_chunk = frames
        .iter()
        .find(|frame| {
            frame.pointer("/choices/0/delta/tool_calls/0/function/arguments")
                == Some(&Value::String("{\"q\":\"x\"}".to_string()))
        })
        .expect("tool arguments chunk");
    assert_eq!(
        args_chunk["choices"][0]["delta"]["tool_calls"][0]["index"],
        1
    );
    assert!(frames
        .iter()
        .any(|frame| { frame["choices"][0]["finish_reason"] == "tool_calls" }));
}

#[test]
fn anthropic_provider_requires_message_stop() {
    let mut chain = RelaySseMainchain::new(ProtocolId::Anthropic, ProtocolId::OpenaiChat);
    push_all(
        &mut chain,
        &[
            json!({"type":"message_start","message":{"id":"msg_3","type":"message","role":"assistant","model":"claude","content":[]}}),
            json!({"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}),
            json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"partial"}}),
        ],
    );
    let error = chain.finish().expect_err("missing message_stop must fail");
    assert!(error.contains("message_stop"), "{error}");
}

#[test]
fn responses_provider_incomplete_projects_chat_length_usage() {
    let mut chain = RelaySseMainchain::new(ProtocolId::Responses, ProtocolId::OpenaiChat);
    let events = vec![
        json!({"type":"response.created","response":{"id":"resp_1","status":"in_progress"}}),
        json!({"type":"response.output_text.delta","delta":"hello"}),
        json!({"type":"response.incomplete","response":{"id":"resp_1","status":"incomplete","incomplete_details":{"reason":"max_output_tokens"},"usage":{"input_tokens":10,"output_tokens":2,"total_tokens":12}}}),
    ];
    let frames = push_all(&mut chain, &events);
    chain
        .finish()
        .expect("incomplete is a valid Responses terminal");

    assert_eq!(frames[0]["choices"][0]["delta"]["role"], "assistant");
    assert_eq!(frames[1]["choices"][0]["delta"]["content"], "hello");
    let finish = frames
        .iter()
        .find(|frame| frame["choices"][0]["finish_reason"] == "length")
        .expect("length finish chunk");
    assert_eq!(finish["choices"][0]["delta"], json!({}));
    let usage = frames
        .iter()
        .find(|frame| frame.get("usage").is_some())
        .expect("usage chunk");
    assert_eq!(usage["choices"], json!([]));
    assert_eq!(usage["usage"]["prompt_tokens"], 10);
    assert_eq!(usage["usage"]["completion_tokens"], 2);
    assert_eq!(usage["usage"]["total_tokens"], 12);
}

#[test]
fn responses_provider_usage_opt_out_suppresses_usage_chunk() {
    let mut chain = RelaySseMainchain::new(ProtocolId::Responses, ProtocolId::OpenaiChat)
        .with_client_include_usage(false);
    let events = vec![
        json!({"type":"response.created","response":{"id":"resp_1","status":"in_progress"}}),
        json!({"type":"response.output_text.delta","delta":"hello"}),
        json!({"type":"response.completed","response":{"id":"resp_1","status":"completed","usage":{"input_tokens":10,"output_tokens":2,"total_tokens":12}}}),
    ];
    let frames = push_all(&mut chain, &events);
    chain.finish().expect("completed stream finishes");
    assert!(frames.iter().all(|frame| frame.get("usage").is_none()));
    assert!(frames
        .iter()
        .any(|frame| { frame["choices"][0]["finish_reason"] == "stop" }));
}

#[test]
fn responses_provider_output_item_done_emits_remaining_tool_call() {
    let mut chain = RelaySseMainchain::new(ProtocolId::Responses, ProtocolId::OpenaiChat);
    let events = vec![
        json!({"type":"response.created","response":{"id":"resp_tool","status":"in_progress"}}),
        json!({"type":"response.output_item.added","output_index":0,"item":{"type":"function_call","call_id":"call_1","name":"lookup","arguments":""}}),
        json!({"type":"response.function_call_arguments.delta","output_index":0,"item_id":"call_1","delta":"{\"q\":\"x\"}"}),
        json!({"type":"response.output_item.done","output_index":0,"item":{"type":"function_call","call_id":"call_1","name":"lookup","arguments":"{\"q\":\"x\"}"}}),
        json!({"type":"response.completed","response":{"id":"resp_tool","status":"completed"}}),
    ];
    let frames = push_all(&mut chain, &events);
    chain.finish().expect("completed stream finishes");
    let tool = frames
        .iter()
        .find(|frame| frame.pointer("/choices/0/delta/tool_calls/0/id").is_some())
        .expect("tool call chunk");
    assert_eq!(
        tool["choices"][0]["delta"]["tool_calls"][0]["function"]["name"],
        "lookup"
    );
    assert_eq!(
        tool["choices"][0]["delta"]["tool_calls"][0]["function"]["arguments"],
        "{\"q\":\"x\"}"
    );
    assert!(frames
        .iter()
        .any(|frame| { frame["choices"][0]["finish_reason"] == "tool_calls" }));
}

#[test]
fn gemini_provider_combined_event_projects_chat_stream() {
    let mut chain = RelaySseMainchain::new(ProtocolId::Gemini, ProtocolId::OpenaiChat);
    let events = vec![json!({
        "responseId":"r_1",
        "modelVersion":"gemini-2.5-pro",
        "candidates":[{
            "index":0,
            "content":{"role":"model","parts":[
                {"thought":true,"text":"hidden"},
                {"text":"visible"}
            ]},
            "finishReason":"STOP"
        }],
        "usageMetadata":{"promptTokenCount":3,"candidatesTokenCount":4,"totalTokenCount":7}
    })];
    let frames = push_all(&mut chain, &events);
    chain.finish().expect("finishReason terminal");
    assert!(frames
        .iter()
        .any(|frame| { frame["choices"][0]["delta"]["reasoning_content"] == "hidden" }));
    assert!(frames
        .iter()
        .any(|frame| { frame["choices"][0]["delta"]["content"] == "visible" }));
    assert!(frames
        .iter()
        .any(|frame| { frame["choices"][0]["finish_reason"] == "stop" }));
    let usage = frames
        .iter()
        .find(|frame| frame.get("usage").is_some())
        .expect("usage chunk");
    assert_eq!(usage["usage"]["prompt_tokens"], 3);
    assert_eq!(usage["usage"]["completion_tokens"], 4);
    assert_eq!(usage["usage"]["total_tokens"], 7);
    assert_eq!(frames[0]["id"], "r_1");
    assert_eq!(frames[0]["model"], "gemini-2.5-pro");
}

#[test]
fn gemini_provider_deferred_usage_after_finish_emits_at_finish() {
    let mut chain = RelaySseMainchain::new(ProtocolId::Gemini, ProtocolId::OpenaiChat);
    let events = vec![
        json!({"responseId":"r_2","candidates":[{"index":0,"content":{"role":"model","parts":[{"text":"hi"}]}}]}),
        json!({"responseId":"r_2","candidates":[{"index":0,"finishReason":"STOP"}]}),
        json!({"responseId":"r_2","usageMetadata":{"promptTokenCount":5,"candidatesTokenCount":1,"totalTokenCount":6}}),
    ];
    let frames = push_all(&mut chain, &events);
    assert!(frames.iter().all(|frame| frame.get("usage").is_none()));
    let deferred = chain.finish().expect("finishReason terminal");
    assert_eq!(deferred.len(), 1);
    assert_eq!(deferred[0]["choices"], json!([]));
    assert_eq!(deferred[0]["usage"]["prompt_tokens"], 5);
    assert_eq!(deferred[0]["usage"]["completion_tokens"], 1);
    assert_eq!(deferred[0]["usage"]["total_tokens"], 6);
}

#[test]
fn gemini_provider_function_call_projects_chat_tool_calls() {
    let mut chain = RelaySseMainchain::new(ProtocolId::Gemini, ProtocolId::OpenaiChat);
    let events = vec![
        json!({
            "responseId":"r_tool",
            "candidates":[{"index":0,"content":{"role":"model","parts":[
                {"functionCall":{"id":"call_1","name":"lookup","args":{"q":"x"}}}
            ]}}]
        }),
        json!({
            "responseId":"r_tool",
            "candidates":[{"index":0,"finishReason":"STOP"}],
            "usageMetadata":{"promptTokenCount":2,"candidatesTokenCount":3,"totalTokenCount":5}
        }),
    ];
    let frames = push_all(&mut chain, &events);
    chain.finish().expect("finishReason terminal");
    let tool = frames
        .iter()
        .find(|frame| frame.pointer("/choices/0/delta/tool_calls/0/id").is_some())
        .expect("tool chunk");
    assert_eq!(
        tool["choices"][0]["delta"]["tool_calls"][0]["function"]["name"],
        "lookup"
    );
    assert_eq!(
        tool["choices"][0]["delta"]["tool_calls"][0]["function"]["arguments"],
        "{\"q\":\"x\"}"
    );
    assert!(frames
        .iter()
        .any(|frame| { frame["choices"][0]["finish_reason"] == "tool_calls" }));
}

#[test]
fn relay_mainchain_same_protocol_roundtrip_and_accumulation() {
    let cases = [
        (
            ProtocolId::OpenaiChat,
            vec![
                json!({"id":"c1","object":"chat.completion.chunk","model":"m","custom":"keep","choices":[{"index":0,"delta":{"role":"assistant"},"finish_reason":null}]}),
                json!({"id":"c1","object":"chat.completion.chunk","model":"m","choices":[{"index":0,"delta":{"content":"hi"},"finish_reason":null}]}),
                json!({"id":"c1","object":"chat.completion.chunk","model":"m","choices":[{"index":0,"delta":{},"finish_reason":"stop"}]}),
            ],
        ),
        (
            ProtocolId::Responses,
            vec![
                json!({"type":"response.created","response":{"id":"r1","model":"m","status":"in_progress"}}),
                json!({"type":"response.output_text.delta","output_index":0,"content_index":0,"delta":"hi"}),
                json!({"type":"response.completed","response":{"id":"r1","model":"m","status":"completed","output":[]}}),
            ],
        ),
        (
            ProtocolId::Anthropic,
            vec![
                json!({"type":"message_start","message":{"id":"m1","type":"message","role":"assistant","model":"m","content":[]}}),
                json!({"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}),
                json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"hi"}}),
                json!({"type":"content_block_stop","index":0}),
                json!({"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":1}}),
                json!({"type":"message_stop"}),
            ],
        ),
        (
            ProtocolId::Gemini,
            vec![
                json!({"responseId":"g1","modelVersion":"m","candidates":[{"index":0,"content":{"role":"model","parts":[{"text":"hi"}]}}]}),
                json!({"responseId":"g1","modelVersion":"m","candidates":[{"index":0,"finishReason":"STOP"}],"usageMetadata":{"promptTokenCount":1,"candidatesTokenCount":1,"totalTokenCount":2}}),
            ],
        ),
    ];
    for (protocol, events) in cases {
        let mut chain = RelaySseMainchain::new(protocol, protocol);
        let frames = push_all(&mut chain, &events);
        assert_eq!(frames.len(), events.len(), "{protocol} passthrough count");
        let response = chain
            .into_accumulated_response()
            .expect("accumulator materializes canonical response");
        assert!(response.id.is_some(), "{protocol} accumulated id");
    }
}
