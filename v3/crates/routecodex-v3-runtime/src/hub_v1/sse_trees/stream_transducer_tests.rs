use super::*;
use crate::sse_object_pipeline::SseObjectConsumerAction;
use routecodex_v3_sse::{
    build_sse_transport_in_01_raw_chunk, SseIncrementalDecoder, SseTransportLimits,
};

struct PassConsumer;

impl SseObjectConsumer for PassConsumer {
    fn consume(
        &mut self,
        _object: &mut crate::sse_object_pipeline::SseObjectFrame,
    ) -> Result<SseObjectConsumerAction, SseObjectError> {
        Ok(SseObjectConsumerAction::Pass)
    }
}

fn frame(input: &'static [u8]) -> SseTransportIn03ValidatedFrameStream {
    let mut decoder = SseIncrementalDecoder::new(SseTransportLimits::default());
    let mut frames = decoder
        .push(build_sse_transport_in_01_raw_chunk(input))
        .expect("decode frame");
    frames.remove(0)
}

#[test]
fn p5_ws1_sse_same_wire_frame_keeps_raw_bytes_on_pass() {
    let input = b"event: response.output_text.delta\ndata: {\"type\":\"response.output_text.delta\",\"delta\":\"hi\"}\n\n";
    let frame = frame(input);
    let output =
        SseStreamTransducer::project_frame(&frame, &mut PassConsumer).expect("pass projects");
    assert_eq!(output.as_ref(), input);
    assert_eq!(frame.frame().raw_bytes_shared().unwrap().as_ref(), input);
}

#[test]
fn p5_ws1_sse_same_wire_retains_original_bytes_allocation() {
    let input = Bytes::from_static(
        b"event: response.output_text.delta\ndata: {\"type\":\"response.output_text.delta\",\"delta\":\"hi\"}\n\n",
    );
    let input_ptr = input.as_ptr();
    let mut transducer = SseStreamTransducer::new(
        V3HubEntryProtocol::Responses,
        V3HubProviderWireProtocol::Responses,
        false,
    );
    let frame = transducer.push_bytes(input).unwrap().remove(0);
    let output = transducer
        .project_same_wire(&frame, &mut PassConsumer, false)
        .expect("same-wire pass");
    assert_eq!(output.as_ptr(), input_ptr);
}

#[test]
fn p5_ws1_sse_transport_keepalive_is_filtered_for_each_protocol_family() {
    let mut decoder = SseIncrementalDecoder::new(SseTransportLimits::default());
    let frames = decoder
        .push(build_sse_transport_in_01_raw_chunk(
            b"data: {\"type\":\"ping\"}\n\ndata: {\"type\":\"response.created\",\"response\":{\"id\":\"r\",\"output\":[]}}\n\n",
        ))
        .expect("decode");
    assert!(SseStreamTransducer::is_transport_keepalive(
        V3HubProviderWireProtocol::Responses,
        frames[0].frame().fields()
    ));
    assert!(!SseStreamTransducer::is_transport_keepalive(
        V3HubProviderWireProtocol::Responses,
        frames[1].frame().fields()
    ));
}

#[test]
fn p5_ws1_sse_transducer_state_tracks_closeout_and_terminal() {
    let mut state = SseStreamTransducer::default();
    state.done_seen = true;
    state.terminal_seen = true;
    assert!(state.done_seen && state.terminal_seen);
    assert!(state.pending_closeout.is_none());
}

#[test]
fn p5_ws1_sse_same_wire_terminal_usage_sniff() {
    let terminal = b"data: {\"type\":\"response.completed\",\"response\":{\"status\":\"completed\",\"usage\":{\"input_tokens\":3,\"output_tokens\":2,\"total_tokens\":5},\"output\":[{\"type\":\"message\",\"content\":[{\"type\":\"output_text\",\"text\":\"ok\"}]}]}}\n\n";
    let usage = SseStreamTransducer::sniff_terminal_usage(terminal)
        .expect("terminal usage must be observable");
    assert_eq!(usage["total_tokens"], 5);
    assert!(SseStreamTransducer::sniff_terminal_usage(
        b"data: {\"type\":\"response.output_text.delta\",\"delta\":\"x\"}\n\n"
    )
    .is_none());
    assert_eq!(
        SseStreamTransducer::sniff_terminal_usage(
            b": keepalive\n\ndata: {\"type\":\"message_delta\",\"usage\":{\"output_tokens\":9}}\n\n"
        )
        .unwrap()["output_tokens"],
        9
    );
    assert!(
        SseStreamTransducer::sniff_terminal_usage(b"data: [DONE]\n\n")
            .unwrap()
            .is_null()
    );
}

#[test]
fn p5_ws1_sse_terminal_usage_supports_multiline_and_all_wire_protocols() {
    for (terminal, expected) in [
        (
            "event: response.completed\r\ndata: {\"type\":\"response.completed\",\r\ndata: \"response\":{\"usage\":{\"total_tokens\":5}}}\r\n\r\n",
            serde_json::json!({"total_tokens":5}),
        ),
        (
            "data: {\"choices\":[{\"index\":0,\"finish_reason\":\"stop\"}],\"usage\":{\"total_tokens\":7}}\n\n",
            serde_json::json!({"total_tokens":7}),
        ),
        (
            "data: {\"type\":\"message_delta\",\"usage\":{\"output_tokens\":9}}\n\n",
            serde_json::json!({"output_tokens":9}),
        ),
        (
            "data: {\"candidates\":[{\"index\":0,\"finishReason\":\"STOP\"}],\"usageMetadata\":{\"totalTokenCount\":11}}\n\n",
            serde_json::json!({"totalTokenCount":11}),
        ),
    ] {
        assert_eq!(SseStreamTransducer::sniff_terminal_usage(terminal.as_bytes()), Some(expected));
    }
    assert!(SseStreamTransducer::sniff_terminal_usage(
        b"data: {\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"ongoing\"}]}}]}\n\n"
    )
    .is_none());
}

#[test]
fn p5_ws1_sse_wire_selection_and_shared_bytes() {
    use V3HubProviderWireProtocol::*;
    for (entry, protocol) in [
        (V3HubEntryProtocol::Responses, Responses),
        (V3HubEntryProtocol::OpenAiChat, OpenAiChat),
        (V3HubEntryProtocol::Anthropic, Anthropic),
        (V3HubEntryProtocol::Gemini, Gemini),
    ] {
        let mut transducer = SseStreamTransducer::new(entry, protocol, false);
        let input =
            Bytes::from_static(b": opaque comment\r\nx-extra: retained\r\ndata: {".as_slice());
        assert!(transducer.push_bytes(input).unwrap().is_empty());
        let frames = transducer
            .push_bytes(Bytes::from_static(b"\"value\":1}\r\n\r\n"))
            .unwrap();
        assert_eq!(frames.len(), 1);
        assert!(transducer.is_same_wire());
        assert!(!SseStreamTransducer::new(entry, protocol, true).is_same_wire());
        transducer.finish().unwrap();
    }
    let mut cross = SseStreamTransducer::new(V3HubEntryProtocol::OpenAiChat, Anthropic, false);
    assert!(!cross.is_same_wire());
    let frames = cross
        .push_bytes(Bytes::from_static(
            b"event: ping\ndata: {\"type\":\"ping\"}\n\ndata: {\"type\":\"message_stop\"}\n\n",
        ))
        .unwrap();
    assert_eq!(frames.len(), 1);
    cross.finish().unwrap();
}
