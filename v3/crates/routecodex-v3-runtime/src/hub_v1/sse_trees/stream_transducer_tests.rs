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
}
