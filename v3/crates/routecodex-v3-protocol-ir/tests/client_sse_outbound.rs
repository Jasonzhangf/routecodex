use bytes::Bytes;
use routecodex_v3_protocol_ir::anthropic_response_outbound::{
    project_v3_anthropic_client_events, project_v3_responses_json_as_anthropic_events,
};
use routecodex_v3_protocol_ir::client_sse_outbound::{
    anthropic_sse_event_semantic, build_v3_anthropic_client_sse_event_chunk,
    build_v3_gemini_client_sse_frame, project_v3_anthropic_client_sse_frames,
    project_v3_gemini_client_sse_frames,
};
use routecodex_v3_sse::{
    SseIncrementalDecoder, SseTransportIn03ValidatedFrameStream, SseTransportLimits,
};
use serde_json::{json, Value};

fn decode_frames(chunks: &[&[u8]]) -> Vec<SseTransportIn03ValidatedFrameStream> {
    let mut decoder = SseIncrementalDecoder::new(SseTransportLimits::default());
    let mut frames = Vec::new();
    for chunk in chunks {
        frames.extend(
            decoder
                .push_bytes(Bytes::copy_from_slice(chunk))
                .expect("valid fixture SSE chunk"),
        );
    }
    decoder.finish().expect("complete fixture SSE");
    frames
}

fn frame_text(frames: &[Vec<u8>]) -> Vec<String> {
    frames
        .iter()
        .map(|frame| String::from_utf8(frame.clone()).expect("utf8 SSE frame"))
        .collect()
}

#[test]
fn anthropic_event_semantic_unwraps_object_data_and_preserves_fallback() {
    let enveloped = json!({"event":"message_start","data":{"type":"message_start","message":{}}});
    assert_eq!(
        anthropic_sse_event_semantic(&enveloped),
        &json!({"type":"message_start","message":{}})
    );
    let bare = json!({"type":"message_delta","delta":{"stop_reason":"end_turn"}});
    assert_eq!(anthropic_sse_event_semantic(&bare), &bare);
    let non_object_data = json!({"event":"ping","data":"raw"});
    assert_eq!(
        anthropic_sse_event_semantic(&non_object_data),
        &non_object_data
    );
}

#[test]
fn anthropic_event_chunk_matches_wire_bytes_and_rejects_incomplete_envelope() {
    let chunk = build_v3_anthropic_client_sse_event_chunk(&json!({
        "event": "message_stop",
        "data": {"type": "message_stop"}
    }))
    .unwrap();
    assert_eq!(
        chunk,
        b"event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n".to_vec()
    );

    let error =
        build_v3_anthropic_client_sse_event_chunk(&json!({"event":"message_delta"})).unwrap_err();
    assert!(error.contains("missing event or data"), "{error}");
}

#[test]
fn anthropic_frames_project_outbound_events_with_last_terminal_index() {
    let events = project_v3_responses_json_as_anthropic_events(&json!({
        "id": "resp_sse",
        "status": "completed",
        "model": "gpt-test",
        "output": [{
            "type": "message",
            "role": "assistant",
            "content": [{"type": "output_text", "text": "hello"}]
        }],
        "usage": {"input_tokens": 2, "output_tokens": 1}
    }))
    .expect("Responses response must project to Anthropic events");
    let projection =
        project_v3_anthropic_client_sse_frames(&project_v3_anthropic_client_events(events))
            .expect("valid Anthropic client events must frame");
    assert_eq!(projection.terminal_frame_index, projection.frames.len() - 1);
    let texts = frame_text(&projection.frames);
    assert!(texts[0].starts_with("event: message_start\ndata: {"));
    assert!(texts
        .iter()
        .any(|text| text.starts_with("event: content_block_delta\n")));
    let last = texts.last().unwrap();
    assert_eq!(
        last,
        "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n"
    );
}

#[test]
fn anthropic_projection_rejects_missing_events_and_invalid_terminal() {
    let error = project_v3_anthropic_client_sse_frames(&json!({})).unwrap_err();
    assert!(
        error.contains("missing events"),
        "missing events must preserve runtime error: {error}"
    );

    let error = project_v3_anthropic_client_sse_frames(&json!({
        "events": [
            {"event": "message_start", "data": {"type": "message_start"}}
        ]
    }))
    .unwrap_err();
    assert!(error.contains("final message_stop terminal"), "{error}");

    let error = project_v3_anthropic_client_sse_frames(&json!({
        "events": [{
            "event": "message_stop",
            "data": {"type": "message_delta"}
        }]
    }))
    .unwrap_err();
    assert!(error.contains("final message_stop terminal"), "{error}");

    let error = project_v3_anthropic_client_sse_frames(&json!({
        "events": [
            {"event": "message_stop", "data": {"type": "message_stop"}},
            {"event": "message_delta"}
        ]
    }))
    .unwrap_err();
    assert!(error.contains("final message_stop terminal"), "{error}");
}

#[test]
fn anthropic_terminal_index_matches_first_marked_message_stop_parity() {
    let projection = project_v3_anthropic_client_sse_frames(&json!({
        "events": [
            {"event": "message_stop", "data": {"type": "message_stop"}},
            {"event": "message_stop", "data": {"type": "message_stop"}}
        ]
    }))
    .expect("sequence whose last event is message_stop is valid");
    assert_eq!(projection.frames.len(), 2);
    assert_eq!(projection.terminal_frame_index, 0);
}

#[test]
fn gemini_client_frame_matches_shared_data_frame_wire_bytes() {
    assert_eq!(
        build_v3_gemini_client_sse_frame(&json!({"candidates": []})).unwrap(),
        b"data: {\"candidates\":[]}\n\n".to_vec()
    );
    assert_eq!(
        build_v3_gemini_client_sse_frame(&json!("x")).unwrap(),
        b"data: \"x\"\n\n".to_vec()
    );
}

#[test]
fn gemini_projection_streams_frames_tracks_terminal_and_rejects_post_terminal() {
    let mut terminal = false;
    let frames = project_v3_gemini_client_sse_frames(
        &mut terminal,
        decode_frames(&[
            br#"data: {"candidates":[{"content":{"role":"model","parts":[{"text":"first"}]},"finishReason":null}]}

"#,
            br#"data: ping

"#,
            br#"data: [DONE]

"#,
        ]),
        |payload| {
            Ok(json!({
                "text": payload.pointer("/candidates/0/content/parts/0/text")
                    .cloned()
                    .unwrap_or(Value::Null)
            }))
        },
    )
    .expect("non-terminal provider frames project");
    assert!(!terminal);
    assert_eq!(
        frame_text(&frames),
        vec!["data: {\"text\":\"first\"}\n\n".to_string()]
    );

    let terminal_frames = project_v3_gemini_client_sse_frames(
        &mut terminal,
        decode_frames(&[br#"data: {"candidates":[{"content":{"parts":[{"text":"done"}]},"finishReason":"STOP"}]}

"#]),
        |payload| Ok(payload),
    )
    .expect("terminal provider frame projects");
    assert!(terminal);
    assert!(String::from_utf8(terminal_frames[0].clone())
        .unwrap()
        .contains("\"finishReason\":\"STOP\""));

    let error = project_v3_gemini_client_sse_frames(
        &mut terminal,
        decode_frames(&[
            br#"data: {"candidates":[{"content":{"parts":[{"text":"late"}]},"finishReason":null}]}

"#,
        ]),
        |payload| Ok(payload),
    )
    .unwrap_err();
    assert_eq!(
        error,
        "Gemini SSE emitted a frame after terminal finishReason"
    );
}

#[test]
fn gemini_projection_surfaces_failure_and_prompt_feedback_terminal() {
    let mut terminal = false;
    let error = project_v3_gemini_client_sse_frames(
        &mut terminal,
        decode_frames(&[
            br#"data: {"error":{"type":"quota","message":"limit reached"}}

"#,
        ]),
        |payload| Ok(payload),
    )
    .unwrap_err();
    assert_eq!(error, "quota: limit reached");
    assert!(!terminal);

    let mut terminal = false;
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let seen_by_callback = std::sync::Arc::clone(&seen);
    let frames = project_v3_gemini_client_sse_frames(
        &mut terminal,
        decode_frames(&[br#"data: {"promptFeedback":{"blockReason":"SAFETY"},"usageMetadata":{"promptTokenCount":3}}

"#]),
        |payload| {
            seen_by_callback.lock().unwrap().push(payload.clone());
            Ok(payload)
        },
    )
    .expect("prompt feedback terminal projects");
    assert!(terminal);
    assert_eq!(frames.len(), 1);
    assert_eq!(seen.lock().unwrap().len(), 1);
    assert_eq!(
        seen.lock().unwrap()[0]["promptFeedback"]["blockReason"],
        "SAFETY"
    );
}

#[test]
fn gemini_projection_rejects_malformed_and_invalid_finish_reason_frames() {
    let error = project_v3_gemini_client_sse_frames(
        &mut false,
        decode_frames(&[b"data: not-json\n\n"]),
        |payload| Ok(payload),
    )
    .unwrap_err();
    assert!(error.contains("malformed"), "{error}");

    let error = project_v3_gemini_client_sse_frames(
        &mut false,
        decode_frames(&[br#"data: {"candidates":[{"finishReason":7}]}

"#]),
        |payload| Ok(payload),
    )
    .unwrap_err();
    assert!(error.contains("finishReason"), "{error}");
}
