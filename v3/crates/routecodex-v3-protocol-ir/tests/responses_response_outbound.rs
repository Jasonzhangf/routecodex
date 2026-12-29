use routecodex_v3_protocol_ir::responses_response_outbound::{
    build_v3_responses_client_sse_json_frame, materialize_v3_responses_terminal_usage,
    project_v3_responses_client_completed_response,
    project_v3_responses_client_event_output_item_done_item, project_v3_responses_client_json_body,
    project_v3_responses_client_sse_frames, strip_v3_response_id_from_json_body,
};
use serde_json::{json, Value};

fn parse_frames(frames: &[Vec<u8>]) -> Vec<(String, Value)> {
    frames
        .iter()
        .map(|frame| {
            let text = std::str::from_utf8(frame).expect("utf8 frame");
            let event = text
                .lines()
                .find_map(|line| line.strip_prefix("event: "))
                .expect("event line")
                .to_string();
            let data = text
                .lines()
                .find_map(|line| line.strip_prefix("data: "))
                .expect("data line");
            (event, serde_json::from_str(data).expect("json data"))
        })
        .collect()
}

fn event_names(frames: &[Vec<u8>]) -> Vec<String> {
    parse_frames(frames)
        .into_iter()
        .map(|(event, _)| event)
        .collect()
}

#[test]
fn done_item_projection_preserves_messages_and_wraps_legacy_output_text() {
    let message = json!({
        "id": "msg_1",
        "type": "message",
        "role": "assistant",
        "status": "completed",
        "content": [{"type": "output_text", "text": "hi", "annotations": []}],
    });
    assert_eq!(
        project_v3_responses_client_event_output_item_done_item(&message),
        message
    );

    let legacy = json!({
        "id": "txt_1",
        "type": "output_text",
        "text": "legacy",
        "annotations": [{"type": "url_citation"}],
    });
    let projected = project_v3_responses_client_event_output_item_done_item(&legacy);
    assert_eq!(projected["type"], "message");
    assert_eq!(projected["role"], "assistant");
    assert_eq!(projected["id"], "txt_1");
    assert_eq!(projected["content"][0]["type"], "output_text");
    assert_eq!(projected["content"][0]["text"], "legacy");
    assert_eq!(
        projected["content"][0]["annotations"],
        json!([{"type": "url_citation"}])
    );
    assert!(projected["content"][0].get("id").is_none());

    let structured = json!({"type": "output_text", "text": {"value": "x"}});
    let projected = project_v3_responses_client_event_output_item_done_item(&structured);
    assert_eq!(projected["content"][0]["text"], "{\"value\":\"x\"}");
    assert!(projected.get("id").is_none());
}

#[test]
fn completed_response_projects_output_items_and_keeps_opaque_fields() {
    let response = json!({
        "id": "resp_1",
        "object": "response",
        "status": "completed",
        "model": "gpt-test",
        "output": [
            {"type": "output_text", "id": "txt_1", "text": "hello"},
            {"type": "message", "id": "msg_1", "role": "assistant", "content": []}
        ],
        "opaque_extension": {"keep": true}
    });
    let projected = project_v3_responses_client_completed_response(&response).unwrap();
    assert_eq!(projected["output"][0]["type"], "message");
    assert_eq!(projected["output"][0]["id"], "txt_1");
    assert_eq!(projected["output"][0]["content"][0]["text"], "hello");
    assert_eq!(projected["output"][1]["type"], "message");
    assert_eq!(projected["opaque_extension"], json!({"keep": true}));
    assert_eq!(projected["status"], "completed");

    assert!(project_v3_responses_client_completed_response(&json!(["not-object"])).is_err());
}

#[test]
fn client_json_body_projection_strips_response_id_on_request() {
    let body = json!({
        "id": "resp_1",
        "object": "response",
        "response": {"id": "resp_nested"},
    });
    let unchanged = project_v3_responses_client_json_body(body.clone(), false);
    assert_eq!(unchanged, body);

    let stripped = project_v3_responses_client_json_body(body, true);
    assert_eq!(stripped["id"], "");
    assert_eq!(stripped["response"]["id"], "");
}

#[test]
fn response_id_strip_helper_reports_changes_for_top_level_and_nested_ids() {
    let mut body = json!({"id": "resp_1", "response": {"id": "resp_2"}});
    assert!(strip_v3_response_id_from_json_body(&mut body));
    assert_eq!(body["id"], "");
    assert_eq!(body["response"]["id"], "");
    assert!(!strip_v3_response_id_from_json_body(&mut body));

    let mut empty = json!({"id": "", "response": {"id": ""}});
    assert!(!strip_v3_response_id_from_json_body(&mut empty));
}

#[test]
fn terminal_usage_materializes_defaults_and_preserves_existing_total() {
    let mut empty = json!({"status": "completed"});
    materialize_v3_responses_terminal_usage(&mut empty);
    assert_eq!(
        empty["usage"],
        json!({"input_tokens": 0, "output_tokens": 0, "total_tokens": 0})
    );

    let mut partial = json!({"usage": {"input_tokens": 10, "output_tokens": 4}});
    materialize_v3_responses_terminal_usage(&mut partial);
    assert_eq!(
        partial["usage"],
        json!({"input_tokens": 10, "output_tokens": 4, "total_tokens": 14})
    );

    let mut explicit_total = json!({"usage": {"total_tokens": 99}});
    materialize_v3_responses_terminal_usage(&mut explicit_total);
    assert_eq!(
        explicit_total["usage"],
        json!({"total_tokens": 99, "input_tokens": 0, "output_tokens": 0})
    );

    let mut malformed_usage = json!({"usage": "bad"});
    materialize_v3_responses_terminal_usage(&mut malformed_usage);
    assert_eq!(
        malformed_usage["usage"],
        json!({"input_tokens": 0, "output_tokens": 0, "total_tokens": 0})
    );

    let mut non_object = json!(["unchanged"]);
    materialize_v3_responses_terminal_usage(&mut non_object);
    assert_eq!(non_object, json!(["unchanged"]));
}

#[test]
fn sse_json_frame_matches_wire_format() {
    let frame = build_v3_responses_client_sse_json_frame("response.created", &json!({"a": 1}));
    assert_eq!(
        frame,
        b"event: response.created\ndata: {\"a\":1}\n\n".to_vec()
    );
}

#[test]
fn client_sse_frames_cover_progress_item_done_and_completed_terminal() {
    let response = json!({
        "id": "resp_s",
        "object": "response",
        "status": "completed",
        "model": "gpt-test",
        "output": [{
            "id": "msg_1",
            "type": "message",
            "role": "assistant",
            "content": [{"type": "output_text", "text": "hi"}]
        }],
        "usage": {"input_tokens": 2, "output_tokens": 1},
        "completed_at": 123,
        "stop_details": {"reason": "done"},
        "gemini_candidate_outcomes": [{"index": 0}]
    });
    let projection = project_v3_responses_client_sse_frames(response, false).unwrap();
    let frames = parse_frames(&projection.frames);
    assert_eq!(
        event_names(&projection.frames),
        vec![
            "response.created",
            "response.in_progress",
            "response.output_item.added",
            "response.content_part.added",
            "response.output_text.delta",
            "response.output_text.done",
            "response.content_part.done",
            "response.output_item.done",
            "response.completed",
        ]
    );
    assert_eq!(projection.terminal_frame_index, frames.len() - 1);

    let progress_response = &frames[0].1["response"];
    assert_eq!(progress_response["id"], "resp_s");
    assert_eq!(progress_response["model"], "gpt-test");
    assert_eq!(progress_response["status"], "in_progress");
    assert_eq!(progress_response["output"], json!([]));
    assert_eq!(progress_response["usage"], Value::Null);
    assert_eq!(progress_response["incomplete_details"], Value::Null);
    assert!(progress_response.get("completed_at").is_none());
    assert!(progress_response.get("stop_details").is_none());
    assert!(progress_response.get("gemini_candidate_outcomes").is_none());
    assert_eq!(frames[1].1["response"], frames[0].1["response"]);

    assert_eq!(frames[2].1["item"]["id"], "msg_1");
    assert_eq!(frames[2].1["item"]["status"], "in_progress");
    assert_eq!(frames[4].1["delta"], "hi");
    assert_eq!(frames[6].1["content_index"], 0);

    let terminal = &frames[8].1["response"];
    assert_eq!(terminal["output"][0]["type"], "message");
    assert_eq!(terminal["output"][0]["content"][0]["text"], "hi");
    assert_eq!(
        terminal["usage"],
        json!({"input_tokens": 2, "output_tokens": 1, "total_tokens": 3})
    );
    assert_eq!(projection.response["usage"]["total_tokens"], 3);
}

#[test]
fn client_sse_terminal_frame_matches_status_variants() {
    let incomplete = json!({
        "id": "resp_incomplete",
        "status": "incomplete",
        "output": [{"id": "txt_1", "type": "output_text", "text": "partial"}]
    });
    let projection = project_v3_responses_client_sse_frames(incomplete, false).unwrap();
    let frames = parse_frames(&projection.frames);
    assert_eq!(frames.last().unwrap().0, "response.incomplete");
    assert_eq!(projection.terminal_frame_index, frames.len() - 1);
    assert_eq!(frames.last().unwrap().1["response"]["status"], "incomplete");
    assert_eq!(
        frames.last().unwrap().1["response"]["output"][0]["type"],
        "message"
    );

    let paused = json!({"id": "resp_paused", "status": "in_progress", "output": []});
    let projection = project_v3_responses_client_sse_frames(paused, false).unwrap();
    let names = event_names(&projection.frames);
    assert_eq!(
        names,
        vec![
            "response.created",
            "response.in_progress",
            "response.in_progress"
        ]
    );
    let last = parse_frames(&projection.frames).pop().unwrap();
    assert_eq!(last.0, "response.in_progress");
    assert_eq!(last.1["response"]["status"], "in_progress");
    assert_eq!(projection.terminal_frame_index, names.len() - 1);

    let failed = json!({
        "id": "resp_failed",
        "status": "failed",
        "error": {"code": "server_error"},
        "output": [{"id": "txt_1", "type": "output_text", "text": "ignored"}]
    });
    let projection = project_v3_responses_client_sse_frames(failed, false).unwrap();
    let names = event_names(&projection.frames);
    assert_eq!(names, vec!["response.failed"]);
    assert_eq!(projection.terminal_frame_index, 0);
    let failed_frame = parse_frames(&projection.frames).pop().unwrap();
    assert_eq!(failed_frame.1["response"]["status"], "failed");
    assert_eq!(failed_frame.1["response"]["error"]["code"], "server_error");
    assert_eq!(
        failed_frame.1["response"]["usage"],
        json!({"input_tokens": 0, "output_tokens": 0, "total_tokens": 0})
    );

    let missing_id = json!({"status": "completed", "output": []});
    let projection = project_v3_responses_client_sse_frames(missing_id, false).unwrap();
    assert_eq!(event_names(&projection.frames), vec!["response.completed"]);
    assert_eq!(projection.terminal_frame_index, 0);
}

#[test]
fn client_sse_frames_strip_response_id_when_requested() {
    let response = json!({
        "id": "resp_secret",
        "status": "completed",
        "output": [{"id": "msg_1", "type": "message", "role": "assistant", "content": []}]
    });
    let projection = project_v3_responses_client_sse_frames(response, true).unwrap();
    assert_eq!(projection.response["id"], "");
    let frames = parse_frames(&projection.frames);
    assert_eq!(frames[0].1["response"]["id"], "");
    assert_eq!(frames[0].1["response"]["id"], "");
    assert_eq!(frames[2].1["response_id"], "");
    assert_eq!(frames.last().unwrap().1["response"]["id"], "");
}

#[test]
fn reasoning_progress_emits_once_for_tool_call_summary() {
    let response = json!({
        "id": "resp_r",
        "status": "completed",
        "output": [
            {
                "type": "reasoning",
                "summary": [{"type": "summary_text", "text": "调用工具 search"}]
            },
            {
                "type": "reasoning",
                "id": "rs_2",
                "summary": [{"type": "summary_text", "text": "调用工具 lookup"}]
            }
        ]
    });
    let projection = project_v3_responses_client_sse_frames(response, false).unwrap();
    let frames = parse_frames(&projection.frames);
    assert_eq!(
        event_names(&projection.frames),
        vec![
            "response.created",
            "response.in_progress",
            "response.output_item.added",
            "response.reasoning_summary_part.added",
            "response.reasoning_summary_text.delta",
            "response.reasoning_summary_text.done",
            "response.reasoning_summary_part.done",
            "response.output_item.done",
            "response.output_item.done",
            "response.completed",
        ]
    );
    assert_eq!(frames[2].1["item"]["id"], "rcc_reason_tool_call");
    assert_eq!(frames[2].1["item"]["status"], "in_progress");
    assert_eq!(frames[2].1["item"]["summary"], json!([]));
    assert_eq!(frames[4].1["delta"], "调用工具 search");
    assert_eq!(frames[5].1["text"], "调用工具 search");
    assert_eq!(frames[7].1["output_index"], 0);
    assert_eq!(frames[8].1["output_index"], 1);
    assert_eq!(frames[8].1["item"]["summary"][0]["text"], "调用工具 lookup");
}

#[test]
fn message_progress_handles_text_empty_and_skipped_parts() {
    let response = json!({
        "id": "resp_m",
        "status": "completed",
        "output": [{
            "type": "message",
            "role": "assistant",
            "content": [
                {"type": "output_text", "text": "hello"},
                {"type": "output_text", "text": ""},
                {"type": "input_image", "image_url": "https://example.com/a.png"},
                {"type": "output_text", "text": "second"}
            ]
        }]
    });
    let projection = project_v3_responses_client_sse_frames(response, false).unwrap();
    let names = event_names(&projection.frames);
    assert_eq!(
        names,
        vec![
            "response.created",
            "response.in_progress",
            "response.output_item.added",
            "response.content_part.added",
            "response.output_text.delta",
            "response.output_text.done",
            "response.content_part.done",
            "response.content_part.added",
            "response.output_text.done",
            "response.content_part.done",
            "response.content_part.added",
            "response.output_text.delta",
            "response.output_text.done",
            "response.content_part.done",
            "response.output_item.done",
            "response.completed",
        ]
    );
    let frames = parse_frames(&projection.frames);
    assert_eq!(frames[2].1["item"]["id"], "msg_resp_m_0");
    assert_eq!(frames[2].1["item"]["role"], "assistant");
    assert_eq!(frames[4].1["delta"], "hello");
    assert_eq!(frames[4].1["item_id"], "msg_resp_m_0");
    assert_eq!(frames[7].1["content_index"], 1);
    assert_eq!(frames[8].1["text"], "");
    assert_eq!(frames[10].1["content_index"], 3);
    assert_eq!(frames[11].1["delta"], "second");
    assert_eq!(frames[14].1["item"]["content"].as_array().unwrap().len(), 4);
}

#[test]
fn message_without_output_text_only_emits_output_item_done() {
    let response = json!({
        "id": "resp_n",
        "status": "completed",
        "output": [{
            "id": "msg_x",
            "type": "message",
            "role": "assistant",
            "content": [{"type": "input_image", "image_url": "https://example.com/a.png"}]
        }]
    });
    let projection = project_v3_responses_client_sse_frames(response, false).unwrap();
    assert_eq!(
        event_names(&projection.frames),
        vec![
            "response.created",
            "response.in_progress",
            "response.output_item.done",
            "response.completed",
        ]
    );
}

#[test]
fn function_call_progress_preserves_string_and_serializes_structured_arguments() {
    let response = json!({
        "id": "resp_f",
        "status": "completed",
        "output": [
            {
                "type": "function_call",
                "id": "fc_1",
                "call_id": "call_1",
                "name": "lookup",
                "arguments": "{\"q\":\"rust\"}"
            },
            {
                "type": "function_call",
                "id": "fc_2",
                "call_id": "call_2",
                "name": "lookup",
                "arguments": {"q": "rust"}
            },
            {
                "type": "function_call",
                "id": "fc_3",
                "call_id": "call_3",
                "name": "lookup"
            },
            {
                "type": "custom_tool_call",
                "id": "ct_1",
                "call_id": "call_4",
                "name": "paint",
                "input": "blue"
            }
        ]
    });
    let projection = project_v3_responses_client_sse_frames(response, false).unwrap();
    let frames = parse_frames(&projection.frames);
    let names = event_names(&projection.frames);
    assert_eq!(
        names,
        vec![
            "response.created",
            "response.in_progress",
            "response.output_item.added",
            "response.function_call_arguments.done",
            "response.output_item.done",
            "response.output_item.added",
            "response.function_call_arguments.done",
            "response.output_item.done",
            "response.output_item.added",
            "response.output_item.done",
            "response.output_item.added",
            "response.output_item.done",
            "response.completed",
        ]
    );
    assert_eq!(frames[2].1["item"]["arguments"], "");
    assert_eq!(frames[3].1["call_id"], "call_1");
    assert_eq!(frames[3].1["arguments"], "{\"q\":\"rust\"}");
    assert_eq!(frames[4].1["item"]["arguments"], "{\"q\":\"rust\"}");
    assert_eq!(frames[5].1["item"]["arguments"], "");
    assert_eq!(frames[6].1["arguments"], "{\"q\":\"rust\"}");
    assert_eq!(frames[8].1["item"].get("arguments"), None);
    assert_eq!(frames[10].1["item"]["input"], "blue");
}

#[test]
fn function_call_progress_requires_call_id() {
    let response = json!({
        "id": "resp_fc",
        "status": "completed",
        "output": [{
            "type": "function_call",
            "id": "fc_missing",
            "name": "lookup",
            "arguments": "{}"
        }]
    });
    let error = project_v3_responses_client_sse_frames(response, false).unwrap_err();
    assert!(error.contains("missing call_id"), "{error}");
}
