//! Attempt-local SSE framing and projection. Protocol event tables and hooks
//! retain semantic ownership; accepted frames still enter the attempt buffer.
use bytes::Bytes;
use routecodex_v3_sse::{SseField, SseTransportIn03ValidatedFrameStream};

use super::V3HubProviderWireProtocol;
use crate::sse_object_pipeline::{
    process_sse_object_frame_shared, SseObjectConsumer, SseObjectError,
};

#[derive(Default)]
pub(crate) struct SseStreamTransducer {
    pub(crate) done_seen: bool,
    pub(crate) terminal_seen: bool,
    pub(crate) pending_closeout: Option<Vec<u8>>,
}

impl SseStreamTransducer {
    /// Parse usage only from a completed terminal frame on the same-wire path.
    pub(crate) fn sniff_terminal_usage(frame: &[u8]) -> Option<serde_json::Value> {
        let text = std::str::from_utf8(frame).ok()?;
        for segment in routecodex_v3_sse::split_sse_text_segments(text) {
            let data = segment
                .lines()
                .find_map(|line| line.strip_prefix("data:"))?
                .trim();
            let event = serde_json::from_str::<serde_json::Value>(data).ok()?;
            if event
                .get("type")
                .and_then(serde_json::Value::as_str)
                .is_some_and(|event_type| {
                    matches!(
                        event_type,
                        "response.completed" | "response.incomplete" | "response.done"
                    )
                })
            {
                // A terminal without provider usage still needs the Runtime's
                // required counters materialized. `Null` records the terminal
                // fact; only a non-terminal frame returns `None`.
                return Some(
                    event
                        .pointer("/response/usage")
                        .or_else(|| event.get("usage"))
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
        let data = super::collect_v3_provider_sse_json_data(fields);
        super::is_v3_provider_sse_transport_keepalive_data(&data)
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
}

#[cfg(test)]
#[path = "stream_transducer_tests.rs"]
mod tests;
