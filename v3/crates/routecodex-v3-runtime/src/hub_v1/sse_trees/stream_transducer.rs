//! Attempt-local SSE framing and projection. Protocol event tables and hooks
//! retain semantic ownership; accepted frames still enter the attempt buffer.
use bytes::Bytes;
use routecodex_v3_sse::{
    SseField, SseIncrementalDecoder, SseTransportError, SseTransportIn03ValidatedFrameStream,
    SseTransportLimits,
};

use super::{V3HubEntryProtocol, V3HubProviderWireProtocol};
use crate::sse_object_pipeline::{
    process_sse_object_frame_shared, SseObjectConsumer, SseObjectError,
};

// @table:decisions object=StreamTransducerTerminalEventTypes module=runtime-stream-transducer
const STREAM_TRANSDUCER_TERMINAL_EVENT_TYPES: &[(&str, bool)] = &[
    ("response.completed", true),
    ("response.incomplete", true),
    ("response.done", true),
    ("message_delta", true),
];

pub(crate) struct SseStreamTransducer {
    decoder: SseIncrementalDecoder,
    same_wire: bool,
    provider_protocol: Option<V3HubProviderWireProtocol>,
    pub(crate) done_seen: bool,
    pub(crate) terminal_seen: bool,
    pub(crate) pending_closeout: Option<Bytes>,
}

impl Default for SseStreamTransducer {
    fn default() -> Self {
        Self {
            decoder: SseIncrementalDecoder::new(SseTransportLimits::default()),
            same_wire: false,
            provider_protocol: None,
            done_seen: false,
            terminal_seen: false,
            pending_closeout: None,
        }
    }
}

impl SseStreamTransducer {
    pub(crate) fn new(
        entry_protocol: V3HubEntryProtocol,
        provider_protocol: V3HubProviderWireProtocol,
        tool_markup_rewrite_enabled: bool,
    ) -> Self {
        let same_wire = !tool_markup_rewrite_enabled
            && matches!(
                (entry_protocol, provider_protocol),
                (
                    V3HubEntryProtocol::Responses,
                    V3HubProviderWireProtocol::Responses
                ) | (
                    V3HubEntryProtocol::Anthropic,
                    V3HubProviderWireProtocol::Anthropic
                ) | (
                    V3HubEntryProtocol::Gemini,
                    V3HubProviderWireProtocol::Gemini
                ) | (
                    V3HubEntryProtocol::OpenAiChat,
                    V3HubProviderWireProtocol::OpenAiChat
                )
            );
        Self {
            same_wire,
            provider_protocol: Some(provider_protocol),
            ..Self::default()
        }
    }

    pub(crate) fn is_same_wire(&self) -> bool {
        self.same_wire
    }

    pub(crate) fn push_bytes(
        &mut self,
        chunk: Bytes,
    ) -> Result<Vec<SseTransportIn03ValidatedFrameStream>, SseTransportError> {
        let mut frames = self.decoder.push_bytes(chunk)?;
        if !self.same_wire {
            if let Some(protocol) = self.provider_protocol {
                frames.retain(|frame| {
                    !Self::is_transport_keepalive(protocol, frame.frame().fields())
                });
            }
        }
        Ok(frames)
    }

    pub(crate) fn finish(self) -> Result<(), SseTransportError> {
        self.decoder.finish()
    }

    pub(crate) fn finish_with_trailing_frame(
        self,
    ) -> Result<Option<SseTransportIn03ValidatedFrameStream>, SseTransportError> {
        self.decoder.finish_with_trailing_frame()
    }

    /// Parse usage only from a completed terminal frame on the same-wire path.
    pub(crate) fn sniff_terminal_usage(frame: &[u8]) -> Option<serde_json::Value> {
        let text = std::str::from_utf8(frame).ok()?;
        if !frame_may_contain_terminal_event(text) {
            return None;
        }
        for segment in routecodex_v3_sse::split_sse_text_segments(text) {
            let data = segment
                .lines()
                .filter_map(|line| line.strip_prefix("data:"))
                .map(|line| line.strip_prefix(' ').unwrap_or(line))
                .collect::<Vec<_>>()
                .join("\n");
            if data.is_empty() {
                continue;
            }
            if data.trim() == "[DONE]" {
                return Some(serde_json::Value::Null);
            }
            let event = serde_json::from_str::<serde_json::Value>(&data).ok()?;
            let event_type = event.get("type").and_then(serde_json::Value::as_str);
            let terminal = event_type.is_some_and(|event_type| {
                routecodex_v3_config::table_fsm::contains_key(
                    STREAM_TRANSDUCER_TERMINAL_EVENT_TYPES,
                    event_type,
                )
            }) || event
                .get("choices")
                .and_then(serde_json::Value::as_array)
                .is_some_and(|choices| {
                    choices.is_empty()
                        || choices.iter().any(|choice| {
                            choice
                                .get("finish_reason")
                                .is_some_and(|reason| !reason.is_null())
                        })
                })
                || event
                    .get("candidates")
                    .and_then(serde_json::Value::as_array)
                    .is_some_and(|candidates| {
                        candidates.iter().any(|candidate| {
                            candidate
                                .get("finishReason")
                                .is_some_and(|reason| !reason.is_null())
                        })
                    });
            if terminal {
                // A terminal without provider usage still needs the Runtime's
                // required counters materialized. `Null` records the terminal
                // fact; only a non-terminal frame returns `None`.
                return Some(
                    event
                        .pointer("/response/usage")
                        .or_else(|| event.get("usage"))
                        .or_else(|| event.get("usageMetadata"))
                        .filter(|usage| !usage.is_null())
                        .cloned()
                        .unwrap_or(serde_json::Value::Null),
                );
            }
        }
        None
    }

    pub(crate) fn is_transport_keepalive(
        provider_protocol: V3HubProviderWireProtocol,
        fields: &[SseField],
    ) -> bool {
        if provider_protocol == V3HubProviderWireProtocol::Responses {
            return super::is_v3_provider_sse_transport_keepalive_frame(fields);
        }
        let data = super::collect_v3_provider_sse_json_data_cow(fields);
        super::is_v3_provider_sse_transport_keepalive_data(data.as_ref())
    }

    /// Hooks run before choosing raw provenance. Pass keeps the shared Bytes;
    /// a required rewrite encodes only the changed frame. This function never
    /// commits client output or bypasses complete-attempt acceptance.
    pub(crate) fn project_frame(
        frame: &SseTransportIn03ValidatedFrameStream,
        consumer: &mut impl SseObjectConsumer,
    ) -> Result<Bytes, SseObjectError> {
        process_sse_object_frame_shared(frame, consumer)
    }

    /// Same-wire frames retain their shared storage unless a registered hook
    /// actually rewrites the object. Terminal usage is sniffed by the caller
    /// only after this projection and its governance complete.
    pub(crate) fn project_same_wire(
        &mut self,
        frame: &SseTransportIn03ValidatedFrameStream,
        consumer: &mut impl SseObjectConsumer,
        terminal: bool,
    ) -> Result<Bytes, SseObjectError> {
        self.terminal_seen |= terminal;
        Self::project_frame(frame, consumer)
    }
}

fn frame_may_contain_terminal_event(text: &str) -> bool {
    [
        "response.completed",
        "response.incomplete",
        "response.done",
        "message_delta",
        "choices",
        "finish_reason",
        "finishReason",
        "candidates",
        "[DONE]",
    ]
    .iter()
    .any(|marker| text.contains(marker))
}

#[cfg(test)]
#[path = "stream_transducer_tests.rs"]
mod tests;
