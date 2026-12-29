use routecodex_v3_protocol_ir::sse_trees::{
    sse_terminal_fsm::V3UpstreamSseTerminalKind as Kind, V3OpenAiChatSseReducerState,
};
use serde_json::json;

#[test]
fn chat_finish_reason_drives_the_terminal_phase_and_projected_choice() {
    for (reason, projected, kind) in [
        ("stop", "stop", Kind::Completed),
        ("StOp", "StOp", Kind::Completed),
        ("length", "length", Kind::Length),
        ("max_tokens", "length", Kind::Length),
        ("max-tokens", "length", Kind::Length),
        ("MAX_OUTPUT_TOKENS", "length", Kind::Length),
        ("max-output-tokens", "length", Kind::Length),
        ("tool_calls", "tool_calls", Kind::ToolCalls),
        ("content_filter", "content_filter", Kind::ContentFilter),
        ("function_call", "function_call", Kind::FunctionCall),
        ("Provider.Extra/Case", "Provider.Extra/Case", Kind::Opaque),
    ] {
        let mut state = V3OpenAiChatSseReducerState::default();
        state
            .apply_chunk(&json!({
                "id":"chat", "object":"chat.completion.chunk",
                "choices":[{"index":0,"delta":{"content":"answer"},"finish_reason":reason}]
            }))
            .unwrap();
        assert_eq!(state.phase.terminal_kind(), Some(kind), "{reason}");
        let output = state.materialize_completion().unwrap();
        assert_eq!(output["choices"][0]["finish_reason"], projected, "{reason}");
        assert_eq!(output["choices"][0]["message"]["content"], "answer");
    }
}
