use super::attempt::{
    is_v3_direct_thinking_terminal_frame, rewrite_v3_direct_thinking_tag_sse_frames,
};
use routecodex_v3_sse::{
    build_v3_sse_transport_in_01_raw_chunk, SseIncrementalDecoder,
    SseTransportIn03ValidatedFrameStream, SseTransportLimits,
};

#[allow(clippy::enum_variant_names)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThinkingTagConsumerPhase {
    ThinkingBuffering,
    ThinkingEmitted,
    ThinkingDone,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThinkingTagConsumerOp {
    EmitBuffered,
    Finish,
}

#[derive(Debug, Clone, Copy)]
struct ThinkingTagConsumerTransition {
    from: ThinkingTagConsumerPhase,
    op: ThinkingTagConsumerOp,
    #[allow(dead_code)] // declarative transition metadata for table extraction
    guard: &'static str,
    to: ThinkingTagConsumerPhase,
    #[allow(dead_code)] // declarative transition metadata for table extraction
    emit: &'static str,
}

// @table:transitions object=ThinkingTagConsumer module=direct-thinking-compat initial=ThinkingBuffering terminal=ThinkingDone
const THINKING_TAG_CONSUMER_TRANSITIONS: &[ThinkingTagConsumerTransition] = &[
    ThinkingTagConsumerTransition {
        from: ThinkingTagConsumerPhase::ThinkingBuffering,
        op: ThinkingTagConsumerOp::EmitBuffered,
        guard: "buffering",
        to: ThinkingTagConsumerPhase::ThinkingEmitted,
        emit: "thinking_tag.emitted",
    },
    ThinkingTagConsumerTransition {
        from: ThinkingTagConsumerPhase::ThinkingBuffering,
        op: ThinkingTagConsumerOp::Finish,
        guard: "always",
        to: ThinkingTagConsumerPhase::ThinkingDone,
        emit: "thinking_tag.finished",
    },
    ThinkingTagConsumerTransition {
        from: ThinkingTagConsumerPhase::ThinkingEmitted,
        op: ThinkingTagConsumerOp::Finish,
        guard: "always",
        to: ThinkingTagConsumerPhase::ThinkingDone,
        emit: "thinking_tag.finished",
    },
];

pub struct DirectThinkingTagConsumer {
    decoder: SseIncrementalDecoder,
    buffered_frames: Vec<SseTransportIn03ValidatedFrameStream>,
    phase: ThinkingTagConsumerPhase,
}

impl Default for DirectThinkingTagConsumer {
    fn default() -> Self {
        Self::new()
    }
}

impl DirectThinkingTagConsumer {
    pub fn new() -> Self {
        Self {
            decoder: SseIncrementalDecoder::new(SseTransportLimits::default()),
            buffered_frames: Vec::new(),
            phase: ThinkingTagConsumerPhase::ThinkingBuffering,
        }
    }

    pub fn phase(&self) -> ThinkingTagConsumerPhase {
        self.phase
    }

    pub fn is_done(&self) -> bool {
        self.phase == ThinkingTagConsumerPhase::ThinkingDone
    }

    pub fn is_passthrough(&self) -> bool {
        self.phase == ThinkingTagConsumerPhase::ThinkingEmitted
    }

    fn advance(&mut self, op: ThinkingTagConsumerOp) {
        let next = routecodex_v3_config::table_fsm::decide_one(
            THINKING_TAG_CONSUMER_TRANSITIONS,
            |row| row.from == self.phase && row.op == op,
            |row| *row,
        )
        .map(|row| row.to)
        .unwrap_or(self.phase);
        self.phase = next;
    }

    /// Feed one raw provider SSE transport chunk while buffering. Returns the
    /// rewritten attempt bytes once a terminal Responses event is observed.
    pub fn push_chunk(&mut self, chunk: &[u8]) -> Result<Option<Vec<u8>>, String> {
        if self.phase != ThinkingTagConsumerPhase::ThinkingBuffering {
            return Ok(None);
        }
        let frames = match self
            .decoder
            .push(build_v3_sse_transport_in_01_raw_chunk(chunk))
        {
            Ok(frames) => frames,
            Err(error) => {
                self.advance(ThinkingTagConsumerOp::Finish);
                return Err(error.to_string());
            }
        };
        self.buffered_frames.extend(frames.iter().cloned());
        if !frames.iter().any(is_v3_direct_thinking_terminal_frame) {
            return Ok(None);
        }
        self.advance(ThinkingTagConsumerOp::EmitBuffered);
        let buffered_frames = std::mem::take(&mut self.buffered_frames);
        rewrite_v3_direct_thinking_tag_sse_frames(&buffered_frames).map(Some)
    }

    /// Finish the decoder at provider EOF and flush any buffered attempt.
    pub fn finish(&mut self) -> Result<Option<Vec<u8>>, String> {
        self.advance(ThinkingTagConsumerOp::Finish);
        let decoder = std::mem::replace(
            &mut self.decoder,
            SseIncrementalDecoder::new(SseTransportLimits::default()),
        );
        decoder.finish().map_err(|error| error.to_string())?;
        if self.buffered_frames.is_empty() {
            return Ok(None);
        }
        let buffered_frames = std::mem::take(&mut self.buffered_frames);
        rewrite_v3_direct_thinking_tag_sse_frames(&buffered_frames).map(Some)
    }

    /// Terminate the consumer after a transport/source error without rewriting.
    pub fn abort(&mut self) {
        self.advance(ThinkingTagConsumerOp::Finish);
    }
}
