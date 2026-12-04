use provider_compat_core::CustomToolFunctionSseState;

pub(crate) fn apply_custom_tool_function_sse_frame(
    frame: &[u8],
    state: &mut CustomToolFunctionSseState,
) -> Vec<u8> {
    let text = String::from_utf8_lossy(frame);
    // Normalize CRLF/CR so the rewrite handles every SSE line terminator.
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    let lines: Vec<String> = normalized
        .split_inclusive('\n')
        .map(ToOwned::to_owned)
        .collect();
    // SSE allows one JSON event to be split across several `data:` lines. The
    // spec joins them with a newline before the payload is interpreted.
    let mut data_payload = String::new();
    for line in &lines {
        let Some(data) = line.strip_prefix("data:") else {
            continue;
        };
        if !data_payload.is_empty() {
            data_payload.push('\n');
        }
        data_payload.push_str(data.trim_end_matches('\n'));
    }
    let Ok(mut payload) = serde_json::from_str::<serde_json::Value>(&data_payload) else {
        return normalized.into_bytes();
    };
    provider_compat_core::apply_custom_tool_function_sse_event_compat(&mut payload, state);
    let serialized = serde_json::to_string(&payload).unwrap_or_else(|_| data_payload.clone());
    let mut output = String::new();
    let mut wrote_data = false;
    for line in &lines {
        if line.strip_prefix("data:").is_some() {
            if !wrote_data {
                output.push_str("data:");
                output.push_str(&serialized);
                output.push('\n');
                wrote_data = true;
            }
            continue;
        }
        if let Some(rest) = line.strip_prefix("event:") {
            if let Some(payload_type) = payload.get("type").and_then(serde_json::Value::as_str) {
                let newline = rest.ends_with('\n');
                output.push_str("event: ");
                output.push_str(payload_type);
                if newline {
                    output.push('\n');
                }
                continue;
            }
        }
        output.push_str(line);
    }
    output.into_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;

    const CUSTOM_TOOL_WIRE_NAME: &str = "routecodex_custom__6170706c795f7061746368";
    const CUSTOM_TOOL_NAME: &str = "apply_patch";

    /// The SSE owner consumes the request-scoped binding the same way the
    /// runtime does. Positive projection tests must start from that binding,
    /// otherwise an empty state legitimately leaves ordinary function frames
    /// untouched.
    fn custom_tool_state() -> CustomToolFunctionSseState {
        let binding =
            provider_compat_core::compile_custom_tool_function_binding(&serde_json::json!({
                "tools": [{"type": "custom", "name": CUSTOM_TOOL_NAME}]
            }));
        CustomToolFunctionSseState::new(binding)
    }

    #[test]
    fn custom_tool_function_sse_drops_partial_function_arguments_frame() {
        let mut state = custom_tool_state();
        let added = format!(
            "event: response.output_item.added\ndata: {{\"type\":\"response.output_item.added\",\"item\":{{\"id\":\"fc_1\",\"type\":\"function_call\",\"call_id\":\"call_1\",\"name\":\"{CUSTOM_TOOL_WIRE_NAME}\",\"arguments\":\"\"}}}}\n\n"
        );
        assert!(!apply_custom_tool_function_sse_frame(added.as_bytes(), &mut state).is_empty());

        let partial = b"event: response.function_call_arguments.delta\ndata: {\"type\":\"response.function_call_arguments.delta\",\"item_id\":\"fc_1\",\"delta\":\"{\\\"input\\\":\\\"*** Begin \"}\n\n";
        let projected = apply_custom_tool_function_sse_frame(partial, &mut state);
        let text = String::from_utf8(projected).expect("projected partial delta");
        assert!(text.contains("event: response.custom_tool_call_input.delta"));
        assert!(text.contains("\"delta\":\"\""));
        assert!(!text.contains("response.function_call_arguments.delta"));
    }

    #[test]
    fn custom_tool_function_sse_projects_crlf_and_cr_frames() {
        for ending in ["\r\n", "\r"] {
            let frame = format!("event: response.output_item.added{ending}data: {{\"type\":\"response.output_item.added\",\"item\":{{\"id\":\"fc_1\",\"type\":\"function_call\",\"call_id\":\"call_1\",\"name\":\"{CUSTOM_TOOL_WIRE_NAME}\",\"arguments\":\"\"}}}}{ending}{ending}");
            let mut state = custom_tool_state();
            let projected = apply_custom_tool_function_sse_frame(frame.as_bytes(), &mut state);
            let text = String::from_utf8(projected).expect("projected frame");
            assert!(text.contains("event: response.output_item.added"), "{text}");
            assert!(text.contains("\"type\":\"custom_tool_call\""), "{text}");
            assert!(!text.contains(CUSTOM_TOOL_WIRE_NAME), "{text}");
        }
    }

    #[test]
    fn custom_tool_function_sse_projects_completed_response() {
        let frame = format!(
            "event: response.completed\ndata: {{\"type\":\"response.completed\",\"response\":{{\"output\":[{{\"id\":\"fc_1\",\"type\":\"function_call\",\"call_id\":\"call_1\",\"name\":\"{CUSTOM_TOOL_WIRE_NAME}\",\"arguments\":\"{{\\\"input\\\":\\\"done\\\"}}\"}}]}}}}"
        );
        let mut state = custom_tool_state();
        let projected = apply_custom_tool_function_sse_frame(frame.as_bytes(), &mut state);
        let text = String::from_utf8(projected).expect("projected completed frame");
        assert!(text.contains("\"type\":\"custom_tool_call\""), "{text}");
        assert!(!text.contains(CUSTOM_TOOL_WIRE_NAME), "{text}");
    }

    #[test]
    fn custom_tool_function_sse_aggregates_multiline_data_before_mapping() {
        let mut state = custom_tool_state();
        let frame = format!(
            "event: response.output_item.done\n\
             data: {{\"type\":\"response.output_item.done\",\n\
             data: \"output_index\":3,\"item\":{{\"id\":\"fc_multi\",\"type\":\"function_call\",\n\
             data: \"call_id\":\"call_multi\",\"name\":\"{CUSTOM_TOOL_WIRE_NAME}\",\"arguments\":\"{{\\\"input\\\":\\\"multi\\\"}}\"}}}}\n\n"
        );
        let projected = apply_custom_tool_function_sse_frame(frame.as_bytes(), &mut state);
        let text = String::from_utf8(projected).expect("projected multiline frame");
        assert_eq!(
            text.lines()
                .filter(|line| line.starts_with("data:"))
                .count(),
            1,
            "{text}"
        );
        let payload: serde_json::Value = serde_json::from_str(
            text.lines()
                .find_map(|line| line.strip_prefix("data:"))
                .expect("projected data line"),
        )
        .expect("projected payload must stay JSON");
        assert_eq!(payload["type"], "response.output_item.done");
        assert_eq!(payload["output_index"], 3);
        assert_eq!(payload["item"]["type"], "custom_tool_call");
        assert_eq!(payload["item"]["id"], "fc_multi");
        assert_eq!(payload["item"]["call_id"], "call_multi");
        assert_eq!(payload["item"]["name"], "apply_patch");
        assert_eq!(payload["item"]["input"], "multi");
        assert!(payload["item"].get("arguments").is_none());
    }

    #[test]
    fn custom_tool_function_sse_preserves_malformed_multiline_data() {
        let mut state = CustomToolFunctionSseState::default();
        let frame = b"event: response.output_item.done\ndata: {\"type\":\"response.output_item.done\"\ndata: malformed\n\n";
        let projected = apply_custom_tool_function_sse_frame(frame, &mut state);
        assert_eq!(
            String::from_utf8(projected).expect("malformed frame stays utf8"),
            "event: response.output_item.done\ndata: {\"type\":\"response.output_item.done\"\ndata: malformed\n\n"
        );
    }

    #[test]
    fn custom_tool_function_sse_leaves_unbound_function_frames_untouched() {
        let mut state = custom_tool_state();
        let frame = b"event: response.output_item.added\ndata: {\"type\":\"response.output_item.added\",\"item\":{\"id\":\"fc_1\",\"type\":\"function_call\",\"call_id\":\"call_1\",\"name\":\"exec_command\",\"arguments\":\"\"}}\n\n";
        let projected = apply_custom_tool_function_sse_frame(frame, &mut state);
        let text = String::from_utf8(projected).expect("unbound frame stays utf8");
        assert!(
            text.contains("\"type\":\"function_call\""),
            "an ordinary function that is not in the binding must stay a function_call: {text}"
        );
        assert!(
            text.contains("\"name\":\"exec_command\""),
            "an ordinary function name must not be rewritten: {text}"
        );
    }
}
