use routecodex_v3_protocol_ir::direct_thinking_compat::{
    analyze_v3_direct_thinking_output, normalize_thinking_json_with_tool_context,
    normalize_v3_direct_thinking_json, output_item_has_complete_tool,
    project_v3_thinking_tag_text_with_tools, rewrite_v3_direct_thinking_attempt,
    rewrite_v3_direct_thinking_tag_sse_frames, trim_confirmed_thinking_marker_prefix,
    DirectThinkingTagConsumer, ThinkingTagConsumerPhase,
};
use routecodex_v3_sse::{
    build_v3_sse_transport_in_01_raw_chunk, SseField, SseIncrementalDecoder,
    SseTransportIn03ValidatedFrameStream, SseTransportLimits,
};
use serde_json::{json, Value};

fn sse_event(event_type: &str, payload: &Value) -> Vec<u8> {
    format!(
        "event: {event_type}\ndata: {}\n\n",
        serde_json::to_string(payload).expect("value serializes")
    )
    .into_bytes()
}

fn event_values(frames: &[Vec<u8>]) -> Vec<Value> {
    frames
        .iter()
        .map(|frame| {
            let text = std::str::from_utf8(frame).expect("frame utf8");
            let data = text
                .lines()
                .filter_map(|line| {
                    line.strip_prefix("data:")
                        .map(|data| data.strip_prefix(' ').unwrap_or(data))
                })
                .collect::<Vec<_>>()
                .join("\n");
            serde_json::from_str(&data).expect("frame data json")
        })
        .collect()
}

fn parse_sse_values(bytes: &[u8]) -> Vec<Value> {
    let mut decoder = SseIncrementalDecoder::new(SseTransportLimits::default());
    let frames = decoder
        .push(build_v3_sse_transport_in_01_raw_chunk(bytes))
        .expect("SSE bytes decode");
    frames
        .iter()
        .filter_map(|frame| {
            frame.frame().fields().iter().find_map(|field| match field {
                SseField::Named { name, value } if name == "data" && value != "[DONE]" => {
                    Some(serde_json::from_str(value).expect("data json"))
                }
                _ => None,
            })
        })
        .collect()
}

fn decode_frames(chunks: &[&[u8]]) -> Vec<SseTransportIn03ValidatedFrameStream> {
    let mut decoder = SseIncrementalDecoder::new(SseTransportLimits::default());
    let mut frames = Vec::new();
    for chunk in chunks {
        frames.extend(
            decoder
                .push(build_v3_sse_transport_in_01_raw_chunk(chunk))
                .expect("frame decodes"),
        );
    }
    frames
}

fn reasoning_message(item_id: &str, text: &str) -> Value {
    json!({
        "id": item_id,
        "type": "message",
        "role": "assistant",
        "content": [{"type": "output_text", "text": text}],
    })
}

#[test]
fn pure_reasoning_attempt_rewrites_to_reasoning_events_without_deltas() {
    let frames = vec![
        sse_event(
            "response.created",
            &json!({
                "type": "response.created",
                "sequence_number": 0,
                "response": {
                    "id": "resp_1",
                    "status": "in_progress",
                    "output": [reasoning_message("msg_1", "")]
                }
            }),
        ),
        sse_event(
            "response.output_item.added",
            &json!({
                "type": "response.output_item.added",
                "output_index": 0,
                "item": {
                    "id": "msg_1",
                    "type": "message",
                    "role": "assistant",
                    "content": [{"type": "output_text", "text": ""}]
                }
            }),
        ),
        sse_event(
            "response.output_text.delta",
            &json!({
                "type": "response.output_text.delta",
                "output_index": 0,
                "item_id": "msg_1",
                "content_index": 0,
                "delta": "<thinking>plan"
            }),
        ),
        sse_event(
            "response.output_text.delta",
            &json!({
                "type": "response.output_text.delta",
                "output_index": 0,
                "item_id": "msg_1",
                "content_index": 0,
                "delta": " now</thinking>"
            }),
        ),
        sse_event(
            "response.content_part.added",
            &json!({
                "type": "response.content_part.added",
                "output_index": 0,
                "item_id": "msg_1",
                "content_index": 0,
                "part": {"type": "output_text", "text": ""}
            }),
        ),
        sse_event(
            "response.output_text.done",
            &json!({
                "type": "response.output_text.done",
                "output_index": 0,
                "item_id": "msg_1",
                "content_index": 0,
                "text": "<thinking>plan now</thinking>"
            }),
        ),
        sse_event(
            "response.content_part.done",
            &json!({
                "type": "response.content_part.done",
                "output_index": 0,
                "item_id": "msg_1",
                "content_index": 0,
                "part": {"type": "output_text", "text": "<thinking>plan now</thinking>"}
            }),
        ),
        sse_event(
            "response.output_item.done",
            &json!({
                "type": "response.output_item.done",
                "output_index": 0,
                "item": {
                    "id": "msg_1",
                    "type": "message",
                    "role": "assistant",
                    "content": [{"type": "output_text", "text": "<thinking>plan now</thinking>"}]
                }
            }),
        ),
        sse_event(
            "response.completed",
            &json!({
                "type": "response.completed",
                "response": {
                    "id": "resp_1",
                    "status": "completed",
                    "output": [
                        reasoning_message("msg_1", "<thinking>plan now</thinking>")
                    ]
                }
            }),
        ),
    ];
    let (rewritten, terminal_index) =
        rewrite_v3_direct_thinking_attempt(&frames).expect("rewrite applies");
    let values = event_values(&rewritten);
    assert_eq!(terminal_index, 7);
    assert_eq!(values.len(), 8);
    assert_eq!(values[0]["type"], "response.created");
    assert_eq!(values[1]["type"], "response.output_item.added");
    assert_eq!(values[1]["item"]["type"], "reasoning");
    assert_eq!(values[1]["item"]["status"], "in_progress");
    assert_eq!(values[1]["item"]["summary"], json!([]));
    assert_eq!(values[2]["type"], "response.reasoning_summary_part.added");
    assert_eq!(values[3]["type"], "response.reasoning_summary_text.delta");
    assert_eq!(values[3]["delta"], "plan now");
    assert_eq!(values[3]["response_id"], "resp_1");
    assert_eq!(values[4]["type"], "response.reasoning_summary_text.done");
    assert_eq!(values[5]["type"], "response.reasoning_summary_part.done");
    assert_eq!(values[6]["type"], "response.output_item.done");
    assert_eq!(values[6]["item"]["type"], "reasoning");
    assert_eq!(values[6]["item"]["summary"][0]["text"], "plan now");
    assert!(values[6]["item"].get("role").is_none());
    assert_eq!(values[7]["type"], "response.completed");
    assert_eq!(values[7]["response"]["output"][0]["type"], "reasoning");
    assert!(!rewritten
        .iter()
        .any(|frame| { std::str::from_utf8(frame).is_ok_and(|text| text.contains("<thinking>")) }));
    assert!(!values
        .iter()
        .any(|value| value["type"] == "response.output_text.delta"));
}

#[test]
fn mixed_attempt_appends_reasoning_item_and_synthesizes_visible_delta() {
    let frames = vec![
        sse_event(
            "response.created",
            &json!({
                "type": "response.created",
                "response": {
                    "id": "resp_2",
                    "status": "in_progress",
                    "output": [reasoning_message("msg_1", "")]
                }
            }),
        ),
        sse_event(
            "response.output_text.delta",
            &json!({
                "type": "response.output_text.delta",
                "output_index": 0,
                "item_id": "msg_1",
                "content_index": 0,
                "delta": "<thinking>reason"
            }),
        ),
        sse_event(
            "response.output_text.done",
            &json!({
                "type": "response.output_text.done",
                "sequence_number": 4,
                "output_index": 0,
                "item_id": "msg_1",
                "content_index": 0,
                "text": "<thinking>reason</thinking>visible"
            }),
        ),
        sse_event(
            "response.output_item.done",
            &json!({
                "type": "response.output_item.done",
                "output_index": 0,
                "item": {
                    "id": "msg_1",
                    "type": "message",
                    "role": "assistant",
                    "status": "completed",
                    "content": [{"type": "output_text", "text": "<thinking>reason</thinking>visible"}]
                }
            }),
        ),
        sse_event(
            "response.completed",
            &json!({
                "type": "response.completed",
                "sequence_number": 5,
                "response": {
                    "id": "resp_2",
                    "status": "completed",
                    "output": [{
                        "id": "msg_1",
                        "type": "message",
                        "role": "assistant",
                        "content": [{"type": "output_text", "text": "<thinking>reason</thinking>visible"}]
                    }],
                    "output_text": "<thinking>reason</thinking>visible",
                    "metadata": {"trace": 1}
                }
            }),
        ),
    ];
    let (rewritten, terminal_index) =
        rewrite_v3_direct_thinking_attempt(&frames).expect("rewrite applies");
    let values = event_values(&rewritten);
    assert_eq!(values[terminal_index]["type"], "response.completed");
    let delta = values
        .iter()
        .find(|value| value["type"] == "response.output_text.delta")
        .expect("visible delta synthesized");
    assert_eq!(delta["delta"], "visible");
    assert_eq!(delta["output_index"], 0);
    assert_eq!(delta["item_id"], "msg_1");
    assert_eq!(delta["content_index"], 0);
    assert_eq!(delta["response_id"], "resp_2");
    let done = values
        .iter()
        .find(|value| value["type"] == "response.output_text.done")
        .expect("done retained");
    assert_eq!(done["text"], "visible");
    assert_eq!(done["sequence_number"], 4);
    let item_done = values
        .iter()
        .find(|value| value["type"] == "response.output_item.done" && value["output_index"] == 0)
        .expect("item done retained");
    assert_eq!(item_done["item"]["content"][0]["text"], "visible");
    assert!(item_done["item"]["status"].is_null());
    let appended_added = values
        .iter()
        .find(|value| value["type"] == "response.output_item.added" && value["output_index"] == 1)
        .expect("appended reasoning item added");
    assert_eq!(appended_added["item"]["id"], "rs_compat_msg_1");
    assert_eq!(appended_added["item"]["type"], "reasoning");
    assert_eq!(appended_added["item"]["summary"], json!([]));
    let appended_done = values
        .iter()
        .find(|value| value["type"] == "response.output_item.done" && value["output_index"] == 1)
        .expect("appended reasoning item done");
    assert_eq!(appended_done["item"]["summary"][0]["text"], "reason");
    let summary_delta = values
        .iter()
        .find(|value| value["type"] == "response.reasoning_summary_text.delta")
        .expect("reasoning summary delta");
    assert_eq!(summary_delta["delta"], "reason");
    assert_eq!(summary_delta["output_index"], 1);
    assert_eq!(summary_delta["item_id"], "rs_compat_msg_1");
    assert_eq!(summary_delta["response_id"], "resp_2");
    let terminal = &values[terminal_index];
    assert_eq!(terminal["sequence_number"], 5);
    assert_eq!(terminal["response"]["metadata"]["trace"], 1);
    assert_eq!(
        terminal["response"]["output"][0]["content"][0]["text"],
        "visible"
    );
    assert_eq!(terminal["response"]["output"][1]["id"], "rs_compat_msg_1");
    assert_eq!(terminal["response"]["output"][1]["type"], "reasoning");
    assert_eq!(terminal["response"]["output_text"], "visible");
    assert!(terminal["response"]["output"]
        .as_array()
        .is_some_and(|items| items.len() == 2));
}

#[test]
fn attempt_rewrites_progress_snapshots_and_trims_partial_marker_prefix() {
    let frames = vec![
        sse_event(
            "response.created",
            &json!({
                "type": "response.created",
                "sequence_number": 1,
                "response": {
                    "id": "resp_3",
                    "status": "in_progress",
                    "output": [reasoning_message("msg_1", "<thin")]
                }
            }),
        ),
        sse_event(
            "response.in_progress",
            &json!({
                "type": "response.in_progress",
                "response": {
                    "id": "resp_3",
                    "status": "in_progress",
                    "output": [reasoning_message("msg_1", "<thinking>plan</thinking>")]
                }
            }),
        ),
        sse_event(
            "response.output_text.done",
            &json!({
                "type": "response.output_text.done",
                "output_index": 0,
                "item_id": "msg_1",
                "content_index": 0,
                "text": "<thinking>plan</thinking>done"
            }),
        ),
        sse_event(
            "response.completed",
            &json!({
                "type": "response.completed",
                "response": {
                    "id": "resp_3",
                    "status": "completed",
                    "output": [reasoning_message("msg_1", "<thinking>plan</thinking>done")]
                }
            }),
        ),
    ];
    let (rewritten, _) = rewrite_v3_direct_thinking_attempt(&frames).expect("rewrite applies");
    let values = event_values(&rewritten);
    assert_eq!(values[0]["type"], "response.created");
    assert_eq!(values[0]["sequence_number"], 1);
    assert_eq!(values[0]["response"]["output"][0]["content"][0]["text"], "");
    assert_eq!(values[1]["type"], "response.in_progress");
    assert_eq!(values[1]["response"]["output"][0]["type"], "reasoning");
    assert_eq!(
        values[1]["response"]["output"][0]["summary"][0]["text"],
        "plan"
    );
    assert!(values[1]["response"]["output"][0].get("content").is_none());
}

#[test]
fn opaque_carrier_non_data_line_and_missing_multipart_index_preserve_attempt() {
    let base_frames = || {
        vec![
            sse_event(
                "response.output_text.delta",
                &json!({
                    "type": "response.output_text.delta",
                    "output_index": 0,
                    "item_id": "msg_1",
                    "content_index": 0,
                    "delta": "<thinking>x</thinking>"
                }),
            ),
            sse_event(
                "response.completed",
                &json!({
                    "type": "response.completed",
                    "response": {
                        "id": "resp_1",
                        "status": "completed",
                        "output": [reasoning_message("msg_1", "<thinking>x</thinking>")]
                    }
                }),
            ),
        ]
    };
    assert!(rewrite_v3_direct_thinking_attempt(&base_frames()).is_some());

    let mut no_terminal = base_frames();
    no_terminal.pop();
    assert!(rewrite_v3_direct_thinking_attempt(&no_terminal).is_none());

    let no_tags = vec![sse_event(
        "response.completed",
        &json!({
            "type": "response.completed",
            "response": {
                "id": "resp_1",
                "status": "completed",
                "output": [reasoning_message("msg_1", "plain")]
            }
        }),
    )];
    assert!(rewrite_v3_direct_thinking_attempt(&no_tags).is_none());

    let mut with_logprobs = base_frames();
    with_logprobs[0] = sse_event(
        "response.output_text.delta",
        &json!({
            "type": "response.output_text.delta",
            "output_index": 0,
            "item_id": "msg_1",
            "content_index": 0,
            "delta": "<thinking>x</thinking>",
            "logprobs": [{"token": "a"}]
        }),
    );
    assert!(rewrite_v3_direct_thinking_attempt(&with_logprobs).is_none());

    let mut with_unknown_field = base_frames();
    with_unknown_field[0] = sse_event(
        "response.output_text.delta",
        &json!({
            "type": "response.output_text.delta",
            "output_index": 0,
            "item_id": "msg_1",
            "content_index": 0,
            "delta": "<thinking>x</thinking>",
            "opaque": {"field": true}
        }),
    );
    assert!(rewrite_v3_direct_thinking_attempt(&with_unknown_field).is_none());

    let mut with_non_data_line = base_frames();
    let payload = json!({
        "type": "response.output_text.delta",
        "output_index": 0,
        "item_id": "msg_1",
        "content_index": 0,
        "delta": "<thinking>x</thinking>"
    });
    with_non_data_line[0] =
        format!("event: response.output_text.delta\nid: 9\ndata: {payload}\n\n").into_bytes();
    assert!(rewrite_v3_direct_thinking_attempt(&with_non_data_line).is_none());

    let multipart = vec![
        sse_event(
            "response.output_text.done",
            &json!({
                "type": "response.output_text.done",
                "output_index": 0,
                "item_id": "msg_1",
                "text": "<thinking>r</thinking>ab"
            }),
        ),
        sse_event(
            "response.completed",
            &json!({
                "type": "response.completed",
                "response": {
                    "id": "resp_1",
                    "status": "completed",
                    "output": [{
                        "id": "msg_1",
                        "type": "message",
                        "role": "assistant",
                        "content": [
                            {"type": "output_text", "text": "<thinking>r</thinking>a"},
                            {"type": "output_text", "text": "b"}
                        ]
                    }]
                }
            }),
        ),
    ];
    assert!(rewrite_v3_direct_thinking_attempt(&multipart).is_none());
}

#[test]
fn sse_frame_rewrite_requires_terminal_and_rewrites_validated_frames() {
    let no_terminal = decode_frames(&[
        b"data: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_1\",\"status\":\"in_progress\"}}\n\n",
    ]);
    assert_eq!(
        rewrite_v3_direct_thinking_tag_sse_frames(&no_terminal).unwrap_err(),
        "thinking-tag compat requires a terminal Responses event"
    );

    let frames = decode_frames(&[
        b"data: {\"type\":\"response.output_text.delta\",\"output_index\":0,\"item_id\":\"msg_1\",\"delta\":\"<thinking>x</thinking>\"}\n\n",
        b"data: {\"type\":\"response.output_text.done\",\"output_index\":0,\"item_id\":\"msg_1\",\"content_index\":0,\"text\":\"<thinking>x</thinking>\"}\n\n",
        b"data: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_1\",\"status\":\"completed\",\"output\":[{\"id\":\"msg_1\",\"type\":\"message\",\"role\":\"assistant\",\"content\":[{\"type\":\"output_text\",\"text\":\"<thinking>x</thinking>\"}]}]}}\n\n",
    ]);
    let bytes = rewrite_v3_direct_thinking_tag_sse_frames(&frames).expect("rewrite succeeds");
    let values = parse_sse_values(&bytes);
    assert_eq!(values.last().unwrap()["type"], "response.completed");
    assert_eq!(
        values.last().unwrap()["response"]["output"][0]["type"],
        "reasoning"
    );
    assert!(values
        .iter()
        .any(|value| value["type"] == "response.reasoning_summary_text.delta"));
}

#[test]
fn consumer_buffers_until_terminal_and_marks_passthrough() {
    let first = b"data: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_1\",\"status\":\"in_progress\"}}\n\n";
    let terminal = b"data: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_1\",\"status\":\"completed\",\"output\":[{\"id\":\"msg_1\",\"type\":\"message\",\"role\":\"assistant\",\"content\":[{\"type\":\"output_text\",\"text\":\"<thinking>x</thinking>\"}]}]}}\n\n";
    let mut consumer = DirectThinkingTagConsumer::new();
    assert_eq!(
        consumer.phase(),
        ThinkingTagConsumerPhase::ThinkingBuffering
    );
    assert!(consumer.push_chunk(first).unwrap().is_none());
    let rewritten = consumer
        .push_chunk(terminal)
        .unwrap()
        .expect("terminal chunk rewrites");
    assert_eq!(consumer.phase(), ThinkingTagConsumerPhase::ThinkingEmitted);
    assert!(consumer.is_passthrough());
    assert!(!consumer.is_done());
    let values = parse_sse_values(&rewritten);
    assert_eq!(
        values.last().unwrap()["response"]["output"][0]["type"],
        "reasoning"
    );
    assert!(consumer
        .push_chunk(b"data: {\"type\":\"response.created\"}\n\n")
        .unwrap()
        .is_none());
    assert!(consumer.is_passthrough());
}

#[test]
fn consumer_finish_handles_empty_missing_terminal_unterminated_and_oversized() {
    let mut empty = DirectThinkingTagConsumer::new();
    assert!(empty.finish().unwrap().is_none());
    assert!(empty.is_done());
    assert!(empty.push_chunk(b"anything").unwrap().is_none());

    let mut missing_terminal = DirectThinkingTagConsumer::new();
    assert!(missing_terminal
        .push_chunk(b"data: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_1\"}}\n\n")
        .unwrap()
        .is_none());
    assert_eq!(
        missing_terminal.finish().unwrap_err(),
        "thinking-tag compat requires a terminal Responses event"
    );
    assert!(missing_terminal.is_done());

    let mut unterminated = DirectThinkingTagConsumer::new();
    assert!(unterminated
        .push_chunk(b"data: {\"type\":\"response.created\"}\n")
        .unwrap()
        .is_none());
    assert_eq!(
        unterminated.finish().unwrap_err(),
        "SSE stream ended before the final frame delimiter"
    );
    assert!(unterminated.is_done());

    let mut oversized = DirectThinkingTagConsumer::new();
    let error = oversized
        .push_chunk(&vec![b'x'; 1024 * 1024 + 1])
        .unwrap_err();
    assert!(error.starts_with("SSE frame exceeds"));
    assert!(oversized.is_done());
}

#[test]
fn shared_text_projection_handles_tools_protected_ranges_and_marker_orders() {
    let tool_text = "<thinking>x</thinking><tool_call><invoke name=\"foo\">";
    let tool_projection = project_v3_thinking_tag_text_with_tools(tool_text, false);
    assert_eq!(tool_projection.visible, tool_text);
    assert!(!tool_projection.tag_observed);

    let nested = project_v3_thinking_tag_text_with_tools(
        "<thinking>a</thinking>mid<thinking>b</thinking>",
        false,
    );
    assert_eq!(nested.visible, "mid");
    assert_eq!(nested.reasoning, vec!["a", "b"]);

    let close_first =
        project_v3_thinking_tag_text_with_tools("</thinking><thinking>x</thinking>", false);
    assert_eq!(close_first.visible, "");
    assert_eq!(close_first.reasoning, vec!["x"]);

    let fenced = project_v3_thinking_tag_text_with_tools(
        "<thinking>a</thinking> ```<thinking>code</thinking>``` <thinking>b</thinking>",
        false,
    );
    assert_eq!(fenced.visible, " ```<thinking>code</thinking>``` ");
    assert_eq!(fenced.reasoning, vec!["a", "b"]);

    let inline = project_v3_thinking_tag_text_with_tools(
        "<thinking>a</thinking> `<thinking>inline</thinking>`",
        false,
    );
    assert_eq!(inline.visible, " `<thinking>inline</thinking>`");
    assert_eq!(inline.reasoning, vec!["a"]);

    let tilde = project_v3_thinking_tag_text_with_tools(
        "~~~<thinking>~</thinking>~~~<thinking>ok</thinking>",
        false,
    );
    assert_eq!(tilde.visible, "~~~<thinking>~</thinking>~~~");
    assert_eq!(tilde.reasoning, vec!["ok"]);

    let quoted = project_v3_thinking_tag_text_with_tools(
        "\"<thinking>q\\\"uote</thinking>\"<thinking>ok</thinking>",
        false,
    );
    assert_eq!(quoted.visible, "\"<thinking>q\\\"uote</thinking>\"");
    assert_eq!(quoted.reasoning, vec!["ok"]);

    let with_tools = project_v3_thinking_tag_text_with_tools("<thinking>body", true);
    assert_eq!(with_tools.visible, "body");
    assert!(with_tools.reasoning.is_empty());
    assert!(with_tools.tag_observed);

    assert_eq!(
        trim_confirmed_thinking_marker_prefix("<think", "<thinking>x</thinking>", false),
        Some("")
    );
    assert_eq!(
        trim_confirmed_thinking_marker_prefix("hi </think", "hi </thinking>x", false),
        Some("hi ")
    );
    assert_eq!(
        trim_confirmed_thinking_marker_prefix("`<think", "`<thinking>x</thinking>`", false),
        None
    );
    assert_eq!(
        trim_confirmed_thinking_marker_prefix("no marker", "<thinking>x</thinking>", false),
        None
    );
}

#[test]
fn output_plan_and_json_normalization_cover_nested_mixed_and_unsupported_items() {
    assert!(output_item_has_complete_tool(
        &json!({"type": "function_call"})
    ));
    assert!(output_item_has_complete_tool(&json!({"type": "tool_call"})));
    assert!(!output_item_has_complete_tool(&json!({"type": "message"})));

    let plans = analyze_v3_direct_thinking_output(&[
        reasoning_message("msg_1", "<thinking>r</thinking>v"),
        json!({"id": "fc_1", "type": "function_call", "call_id": "c1", "name": "f", "arguments": "{}"}),
    ]);
    assert_eq!(plans.len(), 1);
    assert_eq!(plans[0].item_id.as_deref(), Some("msg_1"));
    assert_eq!(plans[0].visible_parts, vec!["v"]);
    assert_eq!(plans[0].reasoning, vec!["r"]);
    assert!(!plans[0].pure_reasoning);

    let mut nested = json!({
        "response": {
            "id": "resp_1",
            "output": [
                {
                    "id": "msg_1",
                    "type": "message",
                    "role": "assistant",
                    "content": [{"type": "output_text", "text": "<thinking>r</thinking>v"}]
                }
            ],
            "output_text": "<thinking>r</thinking>v",
            "metadata": {"trace": 1}
        }
    });
    assert!(normalize_v3_direct_thinking_json(&mut nested));
    assert_eq!(nested["response"]["metadata"]["trace"], 1);
    assert_eq!(nested["response"]["output"][0]["content"][0]["text"], "v");
    assert_eq!(nested["response"]["output"][1]["id"], "rs_compat_msg_1");
    assert_eq!(nested["response"]["output"][1]["summary"][0]["text"], "r");
    assert_eq!(nested["response"]["output_text"], "v");

    let mut pure = json!({
        "output": [{
            "id": "msg_2",
            "type": "message",
            "role": "assistant",
            "text": "<thinking>only</thinking>"
        }],
        "output_text": "<thinking>only</thinking>"
    });
    assert!(normalize_v3_direct_thinking_json(&mut pure));
    assert_eq!(pure["output"][0]["type"], "reasoning");
    assert!(pure["output"][0].get("role").is_none());
    assert!(pure["output"][0].get("text").is_none());
    assert_eq!(pure["output"][0]["summary"][0]["text"], "only");

    let mut output_text_item = json!({
        "output": [{"type": "output_text", "text": "<thinking>x</thinking>hi"}]
    });
    assert!(normalize_v3_direct_thinking_json(&mut output_text_item));
    assert_eq!(output_text_item["output"][0]["text"], "hi");
    assert_eq!(output_text_item["output"][1]["id"], "rs_compat_0");

    let mut with_tools = json!({
        "output": [
            {"id": "fc_1", "type": "function_call", "call_id": "c1", "name": "f", "arguments": "{}"},
            {
                "id": "msg_1",
                "type": "message",
                "role": "assistant",
                "content": [{"type": "output_text", "text": "<thinking>body"}]
            }
        ]
    });
    assert!(normalize_thinking_json_with_tool_context(
        &mut with_tools,
        None
    ));
    assert_eq!(with_tools["output"][1]["content"][0]["text"], "body");
    assert!(normalize_thinking_json_with_tool_context(&mut with_tools, Some(false)) == false);

    let mut annotations = json!({
        "output": [{
            "id": "msg_1",
            "type": "message",
            "role": "assistant",
            "content": [{
                "type": "output_text",
                "text": "<thinking>x</thinking>v",
                "annotations": [{"type": "url"}]
            }]
        }]
    });
    assert!(!normalize_v3_direct_thinking_json(&mut annotations));

    let mut wrong_role = json!({
        "output": [{
            "id": "msg_1",
            "type": "message",
            "role": "user",
            "content": [{"type": "output_text", "text": "<thinking>x</thinking>v"}]
        }]
    });
    assert!(!normalize_v3_direct_thinking_json(&mut wrong_role));

    let mut unknown_field = json!({
        "output": [{
            "id": "msg_1",
            "type": "message",
            "role": "assistant",
            "unknown": true,
            "content": [{"type": "output_text", "text": "<thinking>x</thinking>v"}]
        }]
    });
    assert!(!normalize_v3_direct_thinking_json(&mut unknown_field));

    let mut not_object = json!(["not", "object"]);
    assert!(!normalize_v3_direct_thinking_json(&mut not_object));
}
