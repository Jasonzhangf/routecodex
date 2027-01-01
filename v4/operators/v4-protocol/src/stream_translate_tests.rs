// @chip:circuit-pure
#[cfg(test)]
mod tests {
    use super::super::*;

    #[test]
    fn chat_to_responses_streams_reasoning_text_and_tool_calls_incrementally() {
        let mut tr = StreamTranslator::new(
            WireProtocol::OpenAiChat,
            WireProtocol::OpenAiResponses,
            "m-test",
        );
        let f1 = tr.push_line(
            r#"data: {"id":"c1","model":"m-real","choices":[{"delta":{"reasoning_content":"Think"}}]}"#,
        );
        assert!(f1.iter().any(|f| f.event.as_deref() == Some("response.created")));
        assert!(f1.iter().any(|f| f.event.as_deref() == Some("response.reasoning_summary_text.delta")));

        let f2 = tr.push_line(r#"data: {"choices":[{"delta":{"content":"Hel"}}]}"#);
        assert!(f2.iter().any(|f| f.event.as_deref() == Some("response.output_text.delta")));
        let f3 = tr.push_line(r#"data: {"choices":[{"delta":{"content":"lo"}}]}"#);
        assert!(f3.iter().any(|f| f.event.as_deref() == Some("response.output_text.delta")));

        let f4 = tr.push_line(
            r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call_1","function":{"name":"ping","arguments":"{\"a\":"}}]}}]}"#,
        );
        assert!(f4.iter().any(|f| f.event.as_deref() == Some("response.output_item.added")));
        assert!(f4.iter().any(|f| f.event.as_deref() == Some("response.function_call_arguments.delta")));

        let f5 = tr.push_line(
            r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"1}"}}]},"finish_reason":"tool_calls"}],"usage":{"prompt_tokens":10,"completion_tokens":5}}"#,
        );
        assert!(f5.iter().any(|f| f.event.as_deref() == Some("response.function_call_arguments.delta")));

        let done = tr.finish();
        let completed = done
            .iter()
            .find(|f| f.event.as_deref() == Some("response.completed"))
            .expect("completed event emitted");
        let parsed: Value = serde_json::from_str(&completed.data).unwrap();
        assert_eq!(parsed["response"]["model"], "m-real");
        assert_eq!(parsed["response"]["usage"]["input_tokens"], 10);
        assert_eq!(parsed["response"]["output"].as_array().unwrap().len(), 3);
        assert!(tr.finish().is_empty(), "finish is idempotent");
    }

    #[test]
    fn responses_to_chat_and_chat_to_anthropic_translate_cleanly() {
        let mut r2c = StreamTranslator::new(
            WireProtocol::OpenAiResponses,
            WireProtocol::OpenAiChat,
            "m-r",
        );
        let c1 = r2c.push_line(
            r#"data: {"type":"response.output_text.delta","delta":"world"}"#,
        );
        assert_eq!(c1.len(), 1);
        let v1: Value = serde_json::from_str(&c1[0].data).unwrap();
        assert_eq!(v1["choices"][0]["delta"]["content"], "world");
        let c_done = r2c.finish();
        assert_eq!(c_done.last().unwrap().data, "[DONE]");

        let mut c2a = StreamTranslator::new(
            WireProtocol::OpenAiChat,
            WireProtocol::AnthropicMessages,
            "m-a",
        );
        let a1 = c2a.push_line(r#"data: {"choices":[{"delta":{"content":"hi"}}]}"#);
        assert!(a1.iter().any(|f| f.event.as_deref() == Some("message_start")));
        assert!(a1.iter().any(|f| f.event.as_deref() == Some("content_block_delta")));
        let a_done = c2a.finish();
        assert!(a_done.iter().any(|f| f.event.as_deref() == Some("content_block_stop")));
        assert!(a_done.iter().any(|f| f.event.as_deref() == Some("message_stop")));
    }

    #[test]
    fn anthropic_to_gemini_streams_text_and_finish() {
        let mut a2g = StreamTranslator::new(
            WireProtocol::AnthropicMessages,
            WireProtocol::GeminiChat,
            "gem-1",
        );
        let g1 = a2g.push_line(
            r#"data: {"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"ok"}}"#,
        );
        assert_eq!(g1.len(), 1);
        let parsed: Value = serde_json::from_str(&g1[0].data).unwrap();
        assert_eq!(parsed["candidates"][0]["content"]["parts"][0]["text"], "ok");
        let _ = a2g.push_line(
            r#"data: {"type":"message_delta","delta":{"stop_reason":"end_turn"}}"#,
        );
        let g_done = a2g.finish();
        let fin: Value = serde_json::from_str(&g_done[0].data).unwrap();
        assert_eq!(fin["candidates"][0]["finishReason"], "STOP");
    }
}
