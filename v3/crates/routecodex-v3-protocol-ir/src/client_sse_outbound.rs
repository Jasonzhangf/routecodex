//! Non-OpenAI-Chat Relay client SSE output projection.
//!
//! This module owns the pure protocol side of Anthropic and Gemini client SSE
//! delivery: Anthropic `{"event","data"}` envelope validation, terminal
//! ordering and frame bytes; Gemini provider SSE frame classification,
//! terminal ordering, client payload framing and single-`data` JSON frames.
//! Runtime keeps the SSE transport driver, attempt budget/sealing, fault
//! injection, graph projection callback, and observation/health reporting.

use crate::gemini_terminal_semantics::prompt_block_reason;
use crate::provider_sse_json_codec::{
    classify_v3_provider_sse_json_data, normalize_v3_provider_sse_json_data_for_event_name,
    parse_v3_provider_sse_json_data, ProviderSseCodecProbe, ProviderSseProtocol,
};
use crate::provider_sse_outcome::ProviderSseFrameOutcome;
use routecodex_v3_sse::{
    build_v3_sse_transport_in_02_from_fields,
    build_v3_sse_transport_in_03_from_v3_sse_transport_in_02,
    build_v3_sse_transport_out_04_from_v3_sse_transport_in_03, SseField,
    SseTransportIn03ValidatedFrameStream,
};
use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnthropicClientSseProjection {
    pub frames: Vec<Vec<u8>>,
    pub terminal_frame_index: usize,
}

/// Unwraps an Anthropic SSE envelope: `data` object when present, otherwise
/// the original event object (bare event or JSON message shape).
pub fn anthropic_sse_event_semantic(event: &Value) -> &Value {
    event
        .get("data")
        .filter(|data| data.is_object())
        .unwrap_or(event)
}

/// Encodes one Anthropic `{"event","data"}` envelope as an SSE chunk.
pub fn build_v3_anthropic_client_sse_event_chunk(event: &Value) -> Result<Vec<u8>, String> {
    let (Some(name), Some(data)) = (
        event.get("event").and_then(Value::as_str),
        event.get("data"),
    ) else {
        return Err("typed V3 Anthropic Relay SSE event is missing event or data".to_string());
    };
    encode_v3_client_sse_fields(vec![
        SseField::Named {
            name: "event".to_string(),
            value: name.to_string(),
        },
        SseField::Named {
            name: "data".to_string(),
            value: data.to_string(),
        },
    ])
}

/// Validates the Anthropic client SSE event sequence and encodes every frame.
///
/// The last event must be a `message_stop` envelope whose semantic data type
/// is also `message_stop`. The terminal frame index matches the runtime
/// builder's first `message_stop` marker semantics.
pub fn project_v3_anthropic_client_sse_frames(
    client_response: &Value,
) -> Result<AnthropicClientSseProjection, String> {
    let events = client_response
        .get("events")
        .and_then(Value::as_array)
        .ok_or_else(|| "typed V3 Anthropic Relay SSE projection is missing events".to_string())?;
    let terminal_is_valid = events.last().is_some_and(|event| {
        event.get("event").and_then(Value::as_str) == Some("message_stop")
            && anthropic_sse_event_semantic(event)
                .get("type")
                .and_then(Value::as_str)
                == Some("message_stop")
    });
    if !terminal_is_valid {
        return Err(
            "typed V3 Anthropic Relay SSE projection is missing the final message_stop terminal"
                .to_string(),
        );
    }
    let mut frames = Vec::with_capacity(events.len());
    let mut terminal_frame_index = None;
    for (index, event) in events.iter().enumerate() {
        if terminal_frame_index.is_none()
            && event.get("event").and_then(Value::as_str) == Some("message_stop")
        {
            terminal_frame_index = Some(index);
        }
        frames.push(build_v3_anthropic_client_sse_event_chunk(event)?);
    }
    Ok(AnthropicClientSseProjection {
        frames,
        terminal_frame_index: terminal_frame_index
            .expect("validated Anthropic terminal message_stop must have a frame index"),
    })
}

/// Encodes one Gemini client SSE frame as a single `data:` JSON frame.
pub fn build_v3_gemini_client_sse_frame(client_response: &Value) -> Result<Vec<u8>, String> {
    encode_v3_client_sse_fields(vec![SseField::NamedSeparated {
        name: "data".to_owned(),
        value: client_response.to_string(),
    }])
}

fn encode_v3_client_sse_fields(fields: Vec<SseField>) -> Result<Vec<u8>, String> {
    let decoded =
        build_v3_sse_transport_in_02_from_fields(fields).map_err(|error| error.to_string())?;
    let validated = build_v3_sse_transport_in_03_from_v3_sse_transport_in_02(decoded)
        .map_err(|error| error.to_string())?;
    Ok(build_v3_sse_transport_out_04_from_v3_sse_transport_in_03(&validated).into_bytes())
}

struct GeminiClientSseProbe;

impl ProviderSseCodecProbe for GeminiClientSseProbe {
    fn gemini_prompt_feedback_terminal(&self, event: &Value) -> bool {
        prompt_block_reason(event).is_some()
    }

    fn classify_responses_event(&self, _event: &Value) -> Result<ProviderSseFrameOutcome, String> {
        Err("Gemini client SSE projection does not classify Responses events".to_string())
    }
}

/// Projects a Gemini provider SSE frame sequence into client SSE frames.
///
/// Protocol-ir owns provider frame normalization, keepalive skipping, failure
/// projection, terminal tracking and client frame encoding. The runtime
/// supplies only the graph payload projection callback and its terminal slot.
pub fn project_v3_gemini_client_sse_frames<F>(
    terminal: &mut bool,
    frames: Vec<SseTransportIn03ValidatedFrameStream>,
    mut project_payload: F,
) -> Result<Vec<Vec<u8>>, String>
where
    F: FnMut(Value) -> Result<Value, String>,
{
    let mut projected_frames = Vec::new();
    for frame in frames {
        if *terminal {
            return Err("Gemini SSE emitted a frame after terminal finishReason".into());
        }
        let data = normalize_v3_provider_sse_json_data_for_event_name(
            ProviderSseProtocol::Gemini,
            frame.frame().fields(),
        )?;
        let Some(outcome) = classify_v3_provider_sse_json_data(
            ProviderSseProtocol::Gemini,
            &data,
            &GeminiClientSseProbe,
        )?
        else {
            continue;
        };
        let frame_terminal = match outcome {
            ProviderSseFrameOutcome::Failure { code, message } => {
                return Err(format!("{code}: {message}"));
            }
            ProviderSseFrameOutcome::Terminal | ProviderSseFrameOutcome::TerminalWithoutOutput => {
                true
            }
            ProviderSseFrameOutcome::ContinueBuffering
            | ProviderSseFrameOutcome::StartClientStream => false,
        };
        let payload = parse_v3_provider_sse_json_data(&data)?
            .ok_or_else(|| "provider Gemini SSE semantic frame is empty".to_string())?;
        let client_payload = project_payload(payload)?;
        *terminal = frame_terminal;
        projected_frames.push(build_v3_gemini_client_sse_frame(&client_payload)?);
    }
    Ok(projected_frames)
}
