//! Provider SSE -> canonical Responses response materialization.
//!
//! This module owns per-protocol provider SSE state machines, terminal
//! response construction, error/termination semantics and hook/rewrite
//! orchestration for the Relay Responses path. Transport stream consumption,
//! observation adapters, attempt budgets and health policy stay in runtime.

use crate::anthropic_codec::{
    project_v3_anthropic_message_as_responses_response_with_context,
    validate_anthropic_provider_response_payload, V3AnthropicResponsesProjectionContext,
};
use crate::anthropic_stream::{V3AnthropicSseReducerState, V3AnthropicSseTreeError};
use crate::gemini_terminal_semantics::{candidate_finish_reason, interpret_gemini_terminal};
use crate::projection_drop_log::{V3ProjectionDropContext, V3ProjectionDropRecord};
use crate::provider_responses_classifier::is_v3_cross_protocol_anthropic_sse_event_type;
use crate::provider_sse_json_codec::{
    is_v3_provider_sse_transport_keepalive_frame, normalize_v3_responses_function_call_arguments,
};
use crate::sse_object_pipeline::SseObjectFrame;
use crate::sse_trees::openai_chat_sse_tree::{
    apply_v3_openai_chat_sse_semantic_hook_with_observation, classify_v3_openai_chat_sse_chunk,
    project_v3_openai_chat_sse_chunk_json, V3OpenAiChatSseProtocolMetadata,
    V3OpenAiChatSseReducerState, V3OpenAiChatSseSemanticHook, V3OpenAiChatSseTransportObject,
};
use crate::sse_trees::responses_sse_tree::{
    apply_v3_responses_sse_semantic_hook_with_observation, classify_v3_responses_sse_event,
    classify_v3_responses_sse_output_item, parse_response_container,
    project_v3_responses_sse_event_json, V3ResponsesSseReducerState, V3ResponsesSseSemanticHook,
    V3ResponsesSseTransportObject, V3ResponsesSseTreeError,
};
use crate::sse_trees::sse_terminal_fsm::{
    classify_responses_sse_terminal_event, V3UpstreamSseTerminalKind,
};
use crate::SseObservationErrorSink;
use routecodex_v3_sse::{
    build_v3_sse_transport_in_01_raw_chunk, SseIncrementalDecoder,
    SseTransportIn03ValidatedFrameStream,
};
use serde_json::{json, Value};
use thiserror::Error;

const PROVIDER_RESPONSE_ITEM_EVENT_TYPES: &[(&str, bool)] = &[
    ("response.output_item.added", true),
    ("response.output_item.done", true),
];
const PROVIDER_RESPONSE_PROGRESS_EVENT_TYPES: &[(&str, bool)] =
    &[("response.created", true), ("response.in_progress", true)];
const PROVIDER_TYPED_RESPONSES_EVENT_TYPES: &[(&str, bool)] = &[
    ("response.created", true),
    ("response.in_progress", true),
    ("response.output_item.added", true),
    ("response.output_item.done", true),
    ("response.content_part.added", true),
    ("response.content_part.done", true),
    ("response.output_text.delta", true),
    ("response.output_text.done", true),
    ("response.reasoning_text.delta", true),
    ("response.reasoning_text.done", true),
    ("response.reasoning_summary_part.added", true),
    ("response.reasoning_summary_part.done", true),
    ("response.reasoning_summary_text.delta", true),
    ("response.reasoning_summary_text.done", true),
    ("response.function_call_arguments.delta", true),
    ("response.function_call_arguments.done", true),
    ("response.custom_tool_call_input.delta", true),
    ("response.custom_tool_call_input.done", true),
    ("response.error", true),
    ("response.requires_action", true),
    ("response.done", true),
];

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum RelayProviderSseError {
    #[error("{0}")]
    ProviderSseTransport(String),
    #[error("{0}")]
    ProviderResponseEventCodec(String),
    #[error("{0}")]
    ProviderResponseProjection(String),
    #[error("provider application event {code}: {message}")]
    ProviderApplicationEvent { code: String, message: String },
    #[error("provider semantic failure {code} status {status}: {message}")]
    ProviderResponseSemanticFailure {
        status: u16,
        code: String,
        message: String,
    },
    #[error("provider response event stream failed before response.completed")]
    ProviderEventFailed {
        code: Option<String>,
        message: Option<String>,
    },
}

/// Observation sink supplied by runtime. Typed object notifications, provider
/// event records and projection drops stay observation-only side effects.
pub trait RelayProviderSseObservation: SseObservationErrorSink {
    fn record_typed_object_type(&self, protocol: &str, object_type: &str) -> Result<(), String>;
    fn record_provider_event_json(&self, event: &Value) -> Result<(), String>;
    fn record_response_drops(&self, records: &mut [V3ProjectionDropRecord]);
}

pub fn read_trimmed_string(value: Option<&Value>) -> Option<String> {
    value
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToOwned::to_owned)
}

pub fn parse_relay_provider_sse_frame_value(
    frame: &SseTransportIn03ValidatedFrameStream,
) -> Result<Option<Value>, RelayProviderSseError> {
    let object = SseObjectFrame::from_frame(frame);
    if object.has_data() && !object.is_done() && !object.is_json_valid() {
        return Err(RelayProviderSseError::ProviderResponseEventCodec(
            "V3 Responses Relay response event payload is malformed".to_string(),
        ));
    }
    Ok(object.data_value().cloned())
}

pub fn extract_relay_provider_event_error(payload: &Value) -> Option<RelayProviderSseError> {
    let error = payload.get("error")?;
    let (code, message, semantic_code) = match error {
        Value::Object(error) => {
            let message = read_trimmed_string(error.get("message"))
                .or_else(|| read_trimmed_string(error.get("error")))
                .or_else(|| read_trimmed_string(error.get("detail")));
            let code = read_trimmed_string(error.get("code"));
            let semantic = code.is_some();
            (
                code.or_else(|| read_trimmed_string(error.get("type"))),
                message,
                semantic,
            )
        }
        Value::String(message) => {
            let message = message.trim();
            if message.is_empty() {
                return None;
            }
            (None, Some(message.to_owned()), false)
        }
        _ => return None,
    };
    let code = code.unwrap_or_else(|| "provider_error".to_owned());
    let message = message.unwrap_or_else(|| code.clone());
    Some(if semantic_code {
        RelayProviderSseError::ProviderResponseSemanticFailure {
            status: 502,
            code,
            message,
        }
    } else {
        RelayProviderSseError::ProviderApplicationEvent { code, message }
    })
}

pub fn observe_responses_sse_transport_chunk_typed_with_hook(
    chunk: &[u8],
    decoder: &mut SseIncrementalDecoder,
    observation: Option<&dyn RelayProviderSseObservation>,
    reducer: &mut V3ResponsesSseReducerState,
    hook: &mut impl V3ResponsesSseSemanticHook,
) -> Result<Option<Value>, RelayProviderSseError> {
    let frames = decoder
        .push(build_v3_sse_transport_in_01_raw_chunk(chunk))
        .map_err(|error| RelayProviderSseError::ProviderSseTransport(error.to_string()))?;
    let mut terminal_response = None;
    for frame in frames {
        if let Some(response) = observe_responses_sse_semantic_frame_typed_with_hook(
            &frame,
            observation,
            reducer,
            hook,
        )? {
            terminal_response = Some(response);
            break;
        }
    }
    Ok(terminal_response)
}

pub fn observe_responses_sse_semantic_frame_typed_with_hook(
    frame: &SseTransportIn03ValidatedFrameStream,
    observation: Option<&dyn RelayProviderSseObservation>,
    reducer: &mut V3ResponsesSseReducerState,
    hook: &mut impl V3ResponsesSseSemanticHook,
) -> Result<Option<Value>, RelayProviderSseError> {
    if !frame.frame().raw_utf8_valid() {
        return Err(RelayProviderSseError::ProviderSseTransport(
            "SSE input is not valid UTF-8".to_string(),
        ));
    }
    if is_v3_provider_sse_transport_keepalive_frame(frame.frame().fields()) {
        return Ok(None);
    }
    let object = SseObjectFrame::from_frame(frame);
    if object.is_done() || !object.has_data() {
        return Ok(None);
    }
    if !object.is_json_valid() {
        return Err(RelayProviderSseError::ProviderResponseEventCodec(
            "V3 Responses Relay response event payload is malformed".to_string(),
        ));
    }
    let mut event = object.data_value().cloned().ok_or_else(|| {
        RelayProviderSseError::ProviderResponseEventCodec(
            "V3 Responses Relay response event payload is missing".to_string(),
        )
    })?;
    if !event.is_object() {
        return Ok(None);
    }
    normalize_v3_responses_function_call_arguments(&mut event)
        .map_err(RelayProviderSseError::ProviderResponseEventCodec)?;
    if let Some(error) = extract_relay_provider_event_error(&event) {
        return Err(error);
    }
    let event_type = event
        .get("type")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            RelayProviderSseError::ProviderResponseEventCodec(
                "Responses semantic SSE event payload is missing type".to_string(),
            )
        })?;
    if is_v3_cross_protocol_anthropic_sse_event_type(event_type) {
        return Err(RelayProviderSseError::ProviderResponseEventCodec(format!(
            "provider Responses SSE event type {event_type:?} belongs to Anthropic protocol"
        )));
    }
    if routecodex_v3_config::table_fsm::contains_key(PROVIDER_RESPONSE_ITEM_EVENT_TYPES, event_type)
    {
        if let Some(item) = event.get("item").filter(|value| !value.is_null()) {
            if let Err(V3ResponsesSseTreeError::UnsupportedItemType { item_type }) =
                classify_v3_responses_sse_output_item(item)
            {
                let mut drops = vec![V3ProjectionDropRecord::new_response_drop(
                    "responses",
                    "$.item",
                    "unregistered_output_item_ignored",
                    item.clone(),
                    Value::String(item_type.to_string()),
                    "observe_v3_runtime_responses_sse_semantic_frame_typed_with_hook",
                )];
                emit_response_drops(observation, &mut drops);
                return Ok(None);
            }
        }
    }
    let terminal_original_slots =
        filter_unknown_responses_output_items_in_event_response(&mut event, observation)?;
    let transport_object = V3ResponsesSseTransportObject::new(
        object.event_name().map(ToOwned::to_owned),
        event.clone(),
    );
    let mut semantic = classify_v3_responses_sse_event(&event)
        .map_err(|error| RelayProviderSseError::ProviderResponseEventCodec(error.to_string()))?;
    let protocol = semantic.protocol.clone();
    apply_v3_responses_sse_semantic_hook_with_observation(
        &mut semantic,
        &transport_object,
        &protocol,
        hook,
        observation.map(|value| value as &dyn SseObservationErrorSink),
    )
    .map_err(|error| RelayProviderSseError::ProviderResponseEventCodec(error.to_string()))?;
    let projected_event = project_v3_responses_sse_event_json(&semantic);
    if let Some(observation) = observation {
        observation
            .record_provider_event_json(&projected_event)
            .map_err(RelayProviderSseError::ProviderResponseEventCodec)?;
    }
    apply_relay_responses_typed_event(
        &projected_event,
        reducer,
        &terminal_original_slots,
        observation,
    )
}

pub fn apply_relay_responses_typed_event(
    event: &Value,
    reducer: &mut V3ResponsesSseReducerState,
    terminal_original_slots: &[usize],
    observation: Option<&dyn RelayProviderSseObservation>,
) -> Result<Option<Value>, RelayProviderSseError> {
    if let Some(error) = extract_relay_provider_event_error(event) {
        return Err(error);
    }
    if let Some(event_type) = event.get("type").and_then(Value::as_str).map(str::trim) {
        if is_v3_cross_protocol_anthropic_sse_event_type(event_type) {
            return Err(RelayProviderSseError::ProviderResponseEventCodec(format!(
                "provider Responses SSE event type {event_type:?} belongs to Anthropic protocol"
            )));
        }
        if !is_supported_typed_responses_event(event_type) {
            let mut drops = vec![V3ProjectionDropRecord::new_response_drop(
                "responses",
                "$.type",
                "unregistered_event_ignored",
                event.clone(),
                Value::String(event_type.to_string()),
                "apply_v3_typed_responses_event",
            )];
            emit_response_drops(observation, &mut drops);
            return Ok(None);
        }
    }
    reducer
        .apply_event(event)
        .map_err(|error| RelayProviderSseError::ProviderResponseEventCodec(error.to_string()))?;
    if event
        .get("type")
        .and_then(Value::as_str)
        .map(str::trim)
        .is_some_and(|event_type| {
            routecodex_v3_config::table_fsm::contains_key(
                PROVIDER_RESPONSE_PROGRESS_EVENT_TYPES,
                event_type,
            )
        })
        && event.get("response").is_some()
    {
        reducer.response_output_slots = terminal_original_slots.to_vec();
    }
    match reducer.phase.terminal_kind() {
        Some(V3UpstreamSseTerminalKind::Completed)
        | Some(V3UpstreamSseTerminalKind::Incomplete) => {
            build_relay_responses_terminal_response(event, reducer, terminal_original_slots)
                .map(Some)
        }
        Some(V3UpstreamSseTerminalKind::Failed) | Some(V3UpstreamSseTerminalKind::Cancelled) => {
            let error_obj = event
                .pointer("/response/error")
                .or_else(|| event.get("error"))
                .and_then(Value::as_object);
            let message = error_obj.and_then(|error| {
                read_trimmed_string(error.get("message"))
                    .or_else(|| read_trimmed_string(error.get("error")))
                    .or_else(|| read_trimmed_string(error.get("detail")))
            });
            let structured_code = error_obj.and_then(|error| {
                read_trimmed_string(error.get("code")).or_else(|| {
                    read_trimmed_string(error.get("type")).filter(|kind| kind != "error")
                })
            });
            Err(RelayProviderSseError::ProviderEventFailed {
                code: structured_code,
                message,
            })
        }
        _ => Ok(None),
    }
}

fn emit_response_drops(
    observation: Option<&dyn RelayProviderSseObservation>,
    drops: &mut [V3ProjectionDropRecord],
) {
    if let Some(observation) = observation {
        observation.record_response_drops(drops);
    } else {
        V3ProjectionDropContext::disabled().restamp_response_and_emit(drops);
    }
}

fn filter_unknown_responses_output_items_in_event_response(
    event: &mut Value,
    observation: Option<&dyn RelayProviderSseObservation>,
) -> Result<Vec<usize>, RelayProviderSseError> {
    let Some(output) = event
        .get_mut("response")
        .and_then(Value::as_object_mut)
        .and_then(|response| response.get_mut("output"))
        .and_then(Value::as_array_mut)
    else {
        return Ok(Vec::new());
    };
    let mut retained = Vec::with_capacity(output.len());
    let mut retained_slots = Vec::with_capacity(output.len());
    let mut drops = Vec::new();
    for (original_index, item) in output.drain(..).enumerate() {
        match classify_v3_responses_sse_output_item(&item) {
            Ok(_) => {
                retained.push(item);
                retained_slots.push(original_index);
            }
            Err(V3ResponsesSseTreeError::UnsupportedItemType { item_type }) => {
                drops.push(V3ProjectionDropRecord::new_response_drop(
                    "responses",
                    format!("$.response.output[{original_index}]"),
                    "unregistered_output_item_ignored",
                    item,
                    Value::String(item_type.to_string()),
                    "filter_unknown_responses_output_items_in_event_response",
                ));
            }
            Err(error) => {
                return Err(RelayProviderSseError::ProviderResponseEventCodec(
                    error.to_string(),
                ));
            }
        }
    }
    if !drops.is_empty() {
        emit_response_drops(observation, &mut drops);
    }
    *output = retained;
    Ok(retained_slots)
}

pub fn is_supported_typed_responses_event(event_type: &str) -> bool {
    routecodex_v3_config::table_fsm::contains_key(PROVIDER_TYPED_RESPONSES_EVENT_TYPES, event_type)
        || classify_responses_sse_terminal_event(event_type).is_some()
        || !event_type.starts_with("response.")
        // Provider-owned `response.*` events registered in the provider
        // response event table (for example devsail's standard
        // `response.metadata`) are carried as data-plane extensions exactly
        // like `codex.response.metadata`; unregistered `response.*` types stay
        // unsupported.
        || crate::protocol_maps::map_value(
            crate::protocol_maps::V3TableKind::ProviderResponseEvent,
            "responses",
            event_type,
            crate::protocol_maps::V3TableDirection::Inbound,
        )
        .is_ok_and(|registered| registered.is_some())
}

pub fn build_relay_responses_terminal_response(
    event: &Value,
    reducer: &V3ResponsesSseReducerState,
    terminal_original_slots: &[usize],
) -> Result<Value, RelayProviderSseError> {
    let event_response = event
        .get("response")
        .and_then(|value| parse_response_container(value).ok());
    let container_original_slots = if event_response
        .as_ref()
        .is_some_and(|container| container.output.is_some())
    {
        terminal_original_slots
    } else {
        reducer.response_output_slots.as_slice()
    };
    let mut response = event_response
        .or_else(|| reducer.response.clone())
        .map(|value| value.to_normalized_value())
        .unwrap_or_else(|| json!({}));
    if let Some(scaffold) = &reducer.response {
        let scaffold = scaffold.to_normalized_value();
        if let (Some(target), Some(source)) = (response.as_object_mut(), scaffold.as_object()) {
            for (key, value) in source {
                target.entry(key.clone()).or_insert_with(|| value.clone());
            }
        }
    }
    let object = response.as_object_mut().ok_or_else(|| {
        RelayProviderSseError::ProviderResponseEventCodec(
            "typed Responses terminal response must be an object".to_owned(),
        )
    })?;
    object
        .entry("status".to_owned())
        .or_insert_with(|| Value::String("completed".to_owned()));
    if let Some(required_action) = event.get("required_action") {
        object.insert("required_action".to_owned(), required_action.clone());
    }
    let mut output = object
        .get("output")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut output_slots: Vec<Option<usize>> = (0..output.len())
        .map(|index| {
            container_original_slots
                .get(index)
                .copied()
                .or_else(|| {
                    output[index]
                        .get("output_index")
                        .and_then(Value::as_u64)
                        .and_then(|value| usize::try_from(value).ok())
                })
                .or_else(|| container_original_slots.is_empty().then_some(index))
        })
        .collect();
    for item in reducer
        .items
        .iter()
        .map(|item| item.item().to_normalized_value())
    {
        let output_index = item
            .get("output_index")
            .and_then(Value::as_u64)
            .and_then(|value| usize::try_from(value).ok());
        let identity = item
            .get("call_id")
            .or_else(|| item.get("id"))
            .and_then(Value::as_str);
        if let Some(identity) = identity {
            if let Some(index) = output.iter().position(|existing| {
                existing
                    .get("call_id")
                    .or_else(|| existing.get("id"))
                    .and_then(Value::as_str)
                    == Some(identity)
            }) {
                output[index] = item;
                output_slots[index] = output_index.or(output_slots[index]);
                continue;
            }
        }
        if let Some(output_index) = output_index {
            if let Some(index) = output.iter().enumerate().position(|(idx, existing)| {
                existing
                    .get("output_index")
                    .and_then(Value::as_u64)
                    .and_then(|value| usize::try_from(value).ok())
                    == Some(output_index)
                    || (output_slots.get(idx).copied().flatten() == Some(output_index)
                        && existing.get("type") == item.get("type"))
            }) {
                if typed_output_item_has_payload(&item)
                    || !typed_output_item_has_payload(&output[index])
                {
                    output[index] = item;
                }
                output_slots[index] = Some(output_index);
                continue;
            }
            let insert_at = output_slots
                .iter()
                .position(|slot| slot.is_some_and(|slot| slot >= output_index))
                .unwrap_or(output.len());
            output.insert(insert_at, item);
            output_slots.insert(insert_at, Some(output_index));
        } else {
            output.push(item);
            output_slots.push(None);
        }
    }
    // A provider may send text deltas without output_item events, then close
    // with an empty output array. Retain that accumulated business text in the
    // canonical output consumed by response projection.
    if output.is_empty() && !reducer.output_text.is_empty() {
        output.push(json!({"type":"output_text", "text":reducer.output_text}));
    }
    object.insert("output".to_owned(), Value::Array(output));
    let usage = object
        .entry("usage".to_owned())
        .or_insert_with(|| Value::Object(serde_json::Map::new()));
    if !usage.is_object() {
        *usage = Value::Object(serde_json::Map::new());
    }
    let usage = usage
        .as_object_mut()
        .expect("usage was normalized to an object");
    usage
        .entry("input_tokens".to_owned())
        .or_insert(Value::from(0));
    usage
        .entry("output_tokens".to_owned())
        .or_insert(Value::from(0));
    let input = usage
        .get("input_tokens")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let output = usage
        .get("output_tokens")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    usage
        .entry("total_tokens".to_owned())
        .or_insert(Value::from(input.saturating_add(output)));
    if !reducer.output_text.trim().is_empty() {
        object.insert(
            "output_text".to_owned(),
            Value::String(reducer.output_text.clone()),
        );
    }
    Ok(response)
}

fn typed_output_item_has_payload(item: &Value) -> bool {
    match item.get("type").and_then(Value::as_str) {
        Some("message") => item
            .get("content")
            .and_then(Value::as_array)
            .is_some_and(|parts| !parts.is_empty()),
        Some("refusal") => item
            .get("refusal")
            .and_then(Value::as_str)
            .is_some_and(|text| !text.is_empty()),
        Some("output_text") => item
            .get("text")
            .and_then(Value::as_str)
            .is_some_and(|text| !text.is_empty()),
        Some("function_call") => item
            .get("arguments")
            .and_then(Value::as_str)
            .is_some_and(|args| !args.is_empty()),
        Some("custom_tool_call") => item.get("input").is_some_and(|input| !input.is_null()),
        Some("reasoning") => {
            item.get("summary")
                .and_then(Value::as_array)
                .is_some_and(|summary| !summary.is_empty())
                || item
                    .get("content")
                    .is_some_and(|content| !content.is_null())
        }
        _ => true,
    }
}

pub struct ResponsesProviderSseMaterializer {
    reducer: V3ResponsesSseReducerState,
    terminal_response: Option<Value>,
}

impl Default for ResponsesProviderSseMaterializer {
    fn default() -> Self {
        Self::new()
    }
}

impl ResponsesProviderSseMaterializer {
    pub fn new() -> Self {
        Self {
            reducer: V3ResponsesSseReducerState::default(),
            terminal_response: None,
        }
    }

    pub fn push_frame(
        &mut self,
        frame: &SseTransportIn03ValidatedFrameStream,
        observation: Option<&dyn RelayProviderSseObservation>,
        hook: &mut impl V3ResponsesSseSemanticHook,
    ) -> Result<Option<Value>, RelayProviderSseError> {
        let response = observe_responses_sse_semantic_frame_typed_with_hook(
            frame,
            observation,
            &mut self.reducer,
            hook,
        )?;
        if let Some(response) = &response {
            self.terminal_response = Some(response.clone());
        }
        Ok(response)
    }

    pub fn finish_trailing_frame(
        &mut self,
        trailing: &SseTransportIn03ValidatedFrameStream,
        observation: Option<&dyn RelayProviderSseObservation>,
        hook: &mut impl V3ResponsesSseSemanticHook,
    ) -> Result<(), RelayProviderSseError> {
        if !trailing.frame().raw_utf8_valid() {
            return Err(RelayProviderSseError::ProviderSseTransport(
                "SSE input is not valid UTF-8".to_string(),
            ));
        }
        let object = SseObjectFrame::from_frame(trailing);
        if !object.has_data() || object.is_done() {
            return Err(RelayProviderSseError::ProviderSseTransport(
                "SSE stream ended before the final frame delimiter".to_string(),
            ));
        }
        if object.is_json_valid() {
            return Err(RelayProviderSseError::ProviderSseTransport(
                "SSE stream ended before the final frame delimiter".to_string(),
            ));
        }
        observe_responses_sse_semantic_frame_typed_with_hook(
            trailing,
            observation,
            &mut self.reducer,
            hook,
        )
        .map(|_| ())
    }

    pub fn terminal_response(&self) -> Option<&Value> {
        self.terminal_response.as_ref()
    }
}

pub struct AnthropicProviderSseMaterializer {
    state: V3AnthropicSseReducerState,
}

impl Default for AnthropicProviderSseMaterializer {
    fn default() -> Self {
        Self::new()
    }
}

impl AnthropicProviderSseMaterializer {
    pub fn new() -> Self {
        Self {
            state: V3AnthropicSseReducerState::default(),
        }
    }

    pub fn is_terminal_seen(&self) -> bool {
        self.state.is_message_stop()
    }

    /// Returns `true` when `message_stop` was reached and current-chunk frame
    /// iteration must stop.
    pub fn push_frame(
        &mut self,
        frame: &SseTransportIn03ValidatedFrameStream,
        observation: Option<&dyn RelayProviderSseObservation>,
    ) -> Result<bool, RelayProviderSseError> {
        let Some(event) = parse_relay_provider_sse_frame_value(frame)? else {
            return Ok(false);
        };
        if self.state.is_message_stop() {
            return Err(RelayProviderSseError::ProviderResponseEventCodec(
                "Anthropic provider event stream emitted data after message_stop".to_string(),
            ));
        }
        if let Some(error) = extract_relay_provider_event_error(&event) {
            return Err(error);
        }
        self.state.apply_event(&event).map_err(|error| {
            let message = match error {
                V3AnthropicSseTreeError::DuplicateMessageMismatch => {
                    "Anthropic provider event stream emitted duplicate message_start with different id"
                        .to_owned()
                }
                V3AnthropicSseTreeError::DuplicateMessageAfterBlock => {
                    "Anthropic provider event stream emitted duplicate message_start after content_block_start"
                        .to_owned()
                }
                V3AnthropicSseTreeError::MalformedToolInput => {
                    "Anthropic provider event stream input_json_delta is malformed".to_owned()
                }
                other => other.to_string(),
            };
            RelayProviderSseError::ProviderResponseEventCodec(message)
        })?;
        let event_type = event
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if let Some(observation) = observation {
            observation
                .record_typed_object_type("anthropic", event_type)
                .map_err(RelayProviderSseError::ProviderResponseEventCodec)?;
        }
        validate_anthropic_provider_response_payload(&event, true).map_err(|error| {
            RelayProviderSseError::ProviderResponseEventCodec(error.to_string())
        })?;
        Ok(self.state.is_message_stop())
    }

    pub fn finish(
        self,
        observation: Option<&dyn RelayProviderSseObservation>,
        anthropic_context: &V3AnthropicResponsesProjectionContext,
    ) -> Result<Value, RelayProviderSseError> {
        if !self.state.is_message_stop() {
            return Err(RelayProviderSseError::ProviderResponseEventCodec(
                "Anthropic provider event stream ended without message_stop".to_string(),
            ));
        }
        let anthropic_message = self.state.to_message_value().map_err(|error| {
            let message = match error {
                V3AnthropicSseTreeError::MalformedToolInput => {
                    "Anthropic provider event stream input_json_delta is malformed".to_owned()
                }
                other => other.to_string(),
            };
            RelayProviderSseError::ProviderResponseEventCodec(message)
        })?;
        if let Some(observation) = observation {
            observation
                .record_provider_event_json(&anthropic_message)
                .map_err(RelayProviderSseError::ProviderResponseEventCodec)?;
        }
        let response = project_v3_anthropic_message_as_responses_response_with_context(
            &anthropic_message,
            anthropic_context,
        )
        .map_err(|error| RelayProviderSseError::ProviderResponseProjection(error.to_string()))?;
        if let Some(observation) = observation {
            observation
                .record_provider_event_json(&response)
                .map_err(RelayProviderSseError::ProviderResponseEventCodec)?;
        }
        Ok(response)
    }
}

pub struct OpenAiChatProviderSseMaterializer {
    reducer: V3OpenAiChatSseReducerState,
    done_seen: bool,
    terminal_seen: bool,
    terminal_usage_closeout_seen: bool,
    stop_after_terminal: bool,
}

impl Default for OpenAiChatProviderSseMaterializer {
    fn default() -> Self {
        Self::new()
    }
}

impl OpenAiChatProviderSseMaterializer {
    pub fn new() -> Self {
        Self {
            reducer: V3OpenAiChatSseReducerState::default(),
            done_seen: false,
            terminal_seen: false,
            terminal_usage_closeout_seen: false,
            stop_after_terminal: false,
        }
    }

    pub fn terminal_seen(&self) -> bool {
        self.terminal_seen
    }

    pub fn should_stop(&self) -> bool {
        (self.terminal_seen && (self.terminal_usage_closeout_seen || self.done_seen))
            || self.stop_after_terminal
    }

    pub fn needs_transport_finish(&self) -> bool {
        !self.terminal_seen && !self.stop_after_terminal
    }

    /// Returns `false` when current-chunk frame iteration must stop after a
    /// terminal tail boundary.
    pub fn push_frame(
        &mut self,
        frame: &SseTransportIn03ValidatedFrameStream,
        observation: Option<&dyn RelayProviderSseObservation>,
        hook: &mut impl V3OpenAiChatSseSemanticHook,
    ) -> Result<bool, RelayProviderSseError> {
        let object = SseObjectFrame::from_frame(frame);
        if !object.has_data() {
            return Ok(true);
        }
        if object.is_done() {
            // `[DONE]` is transport closeout, not semantic terminality. If
            // the gateway omitted finish_reason, clean-EOF materialization
            // decides whether the accumulated output is valid.
            self.done_seen = true;
            return Ok(true);
        }
        if !object.is_json_valid() {
            if self.terminal_seen {
                self.stop_after_terminal = true;
                return Ok(false);
            }
            return Err(RelayProviderSseError::ProviderResponseEventCodec(
                "OpenAI Chat provider event stream event is malformed".to_string(),
            ));
        }
        let event = object.data_value().cloned().ok_or_else(|| {
            RelayProviderSseError::ProviderResponseEventCodec(
                "OpenAI Chat provider event stream event is missing".to_string(),
            )
        })?;
        if !event.is_object() {
            if self.terminal_seen {
                self.stop_after_terminal = true;
                return Ok(false);
            }
            return Ok(true);
        }
        if self.done_seen {
            if is_v3_openai_chat_ping_tail_frame(&serde_json::to_string(&event).unwrap_or_default())
            {
                return Ok(true);
            }
            if self.terminal_seen {
                self.stop_after_terminal = true;
                return Ok(false);
            }
            return Err(RelayProviderSseError::ProviderResponseEventCodec(
                "OpenAI Chat provider event stream emitted data after [DONE]".to_string(),
            ));
        }
        if self.terminal_seen
            && !is_v3_openai_chat_empty_sse_tail_sentinel(&event)
            && !is_v3_openai_chat_usage_closeout_frame(&event)
        {
            self.stop_after_terminal = true;
            return Ok(false);
        }
        if let Some(error) = extract_relay_provider_event_error(&event) {
            return Err(error);
        }
        if let Some(message) = openai_chat_provider_network_error_message(&event) {
            return Err(RelayProviderSseError::ProviderResponseSemanticFailure {
                status: 502,
                code: "network_error".to_owned(),
                message,
            });
        }
        if self.terminal_seen && is_v3_openai_chat_empty_sse_tail_sentinel(&event) {
            return Ok(true);
        }
        validate_openai_chat_provider_sse_payload(&event)?;
        let transport = V3OpenAiChatSseTransportObject::new(
            object.event_name().map(ToOwned::to_owned),
            event.clone(),
        );
        let protocol = V3OpenAiChatSseProtocolMetadata::from_chunk(&event).map_err(|error| {
            RelayProviderSseError::ProviderResponseEventCodec(error.to_string())
        })?;
        let mut semantic = classify_v3_openai_chat_sse_chunk(&event).map_err(|error| {
            RelayProviderSseError::ProviderResponseEventCodec(error.to_string())
        })?;
        apply_v3_openai_chat_sse_semantic_hook_with_observation(
            &mut semantic,
            &transport,
            &protocol,
            hook,
            observation.map(|value| value as &dyn SseObservationErrorSink),
        )
        .map_err(|error| RelayProviderSseError::ProviderResponseEventCodec(error.to_string()))?;
        let projected = project_v3_openai_chat_sse_chunk_json(&semantic);
        if let Some(observation) = observation {
            observation
                .record_provider_event_json(&projected)
                .map_err(RelayProviderSseError::ProviderResponseEventCodec)?;
        }
        self.reducer.apply_chunk(&projected).map_err(|error| {
            RelayProviderSseError::ProviderResponseEventCodec(error.to_string())
        })?;
        if self.terminal_seen && is_v3_openai_chat_usage_closeout_frame(&projected) {
            self.terminal_usage_closeout_seen = true;
        }
        self.terminal_seen = self.reducer.phase.is_terminal();
        Ok(true)
    }

    pub fn finish(self) -> Result<Value, RelayProviderSseError> {
        if !self.terminal_seen {
            return Err(RelayProviderSseError::ProviderResponseEventCodec(
                "OpenAI Chat provider stream reached EOF without a semantic terminal".to_string(),
            ));
        }
        self.reducer
            .materialize_completion()
            .map_err(|error| RelayProviderSseError::ProviderResponseEventCodec(error.to_string()))
    }
}

fn validate_openai_chat_provider_sse_payload(payload: &Value) -> Result<(), RelayProviderSseError> {
    let object = payload.as_object().ok_or_else(|| {
        RelayProviderSseError::ProviderResponseEventCodec(
            "OpenAI Chat codec payload must be an object".to_string(),
        )
    })?;
    if object.get("object").and_then(Value::as_str) != Some("chat.completion.chunk")
        || !matches!(object.get("choices"), Some(Value::Array(_)))
    {
        return Err(RelayProviderSseError::ProviderResponseEventCodec(
            "OpenAI Chat SSE event is malformed".to_string(),
        ));
    }
    Ok(())
}

fn is_v3_openai_chat_ping_tail_frame(data: &str) -> bool {
    let Ok(value) = serde_json::from_str::<Value>(data) else {
        return false;
    };
    if value.get("type").and_then(Value::as_str) == Some("ping") {
        return true;
    }
    // Chat-style gateways emit a non-semantic settlement frame after [DONE]
    // (e.g. `{"choices":[],"cost":"0"}`): empty choices carry no content or
    // tool-call delta, so it is a benign protocol tail frame, not corruption.
    matches!(
        value.get("choices").and_then(Value::as_array),
        Some(choices) if choices.is_empty()
    )
}

fn is_v3_openai_chat_empty_sse_tail_sentinel(event: &Value) -> bool {
    let Some(object) = event.as_object() else {
        return false;
    };
    object
        .get("id")
        .and_then(Value::as_str)
        .is_some_and(str::is_empty)
        && object
            .get("object")
            .and_then(Value::as_str)
            .is_some_and(str::is_empty)
        && object
            .get("choices")
            .and_then(Value::as_array)
            .is_some_and(|choices| choices.is_empty())
}

fn is_v3_openai_chat_usage_closeout_frame(event: &Value) -> bool {
    event
        .get("choices")
        .and_then(Value::as_array)
        .is_some_and(|choices| choices.is_empty())
        && event.get("usage").is_some_and(|usage| !usage.is_null())
}

fn openai_chat_provider_network_error_message(event: &Value) -> Option<String> {
    let choices = event.get("choices").and_then(Value::as_array)?;
    choices.iter().find_map(|choice| {
        (choice.get("finish_reason").and_then(Value::as_str) == Some("network_error"))
            .then(|| "OpenAI Chat provider emitted finish_reason=network_error".to_owned())
    })
}

pub struct GeminiProviderSseMaterializer {
    response: Value,
}

impl Default for GeminiProviderSseMaterializer {
    fn default() -> Self {
        Self::new()
    }
}

impl GeminiProviderSseMaterializer {
    pub fn new() -> Self {
        Self {
            response: Value::Object(serde_json::Map::new()),
        }
    }

    pub fn push_frame(
        &mut self,
        frame: &SseTransportIn03ValidatedFrameStream,
        observation: Option<&dyn RelayProviderSseObservation>,
    ) -> Result<(), RelayProviderSseError> {
        let Some(event) = parse_relay_provider_sse_frame_value(frame)? else {
            return Ok(());
        };
        if let Some(error) = extract_relay_provider_event_error(&event) {
            return Err(error);
        }
        if let Some(observation) = observation {
            observation
                .record_provider_event_json(&event)
                .map_err(RelayProviderSseError::ProviderResponseEventCodec)?;
        }
        let event_row = event.as_object().ok_or_else(|| {
            RelayProviderSseError::ProviderResponseEventCodec(
                "Gemini event must be an object".into(),
            )
        })?;
        for (key, value) in event_row {
            if key != "candidates" {
                self.response[key] = value.clone();
            }
        }
        let Some(candidates) = event.get("candidates").and_then(Value::as_array) else {
            return Ok(());
        };
        if self
            .response
            .get("candidates")
            .and_then(Value::as_array)
            .is_none()
        {
            self.response["candidates"] = Value::Array(Vec::new());
        }
        for (ordinal, candidate) in candidates.iter().enumerate() {
            let index = candidate
                .get("index")
                .and_then(Value::as_u64)
                .unwrap_or(ordinal as u64);
            let accumulated = self.response["candidates"].as_array_mut().unwrap();
            let position = accumulated.iter().enumerate().find_map(|(ordinal, row)| {
                (row.get("index")
                    .and_then(Value::as_u64)
                    .unwrap_or(ordinal as u64)
                    == index)
                    .then_some(ordinal)
            });
            if let Some(position) = position {
                let current = &mut accumulated[position];
                let has_parts = current.pointer("/content/parts").is_some()
                    || candidate.pointer("/content/parts").is_some();
                let mut parts = current
                    .pointer("/content/parts")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                parts.extend(
                    candidate
                        .pointer("/content/parts")
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten()
                        .cloned(),
                );
                for (key, value) in candidate.as_object().ok_or_else(|| {
                    RelayProviderSseError::ProviderResponseEventCodec(
                        "Gemini candidate must be an object".into(),
                    )
                })? {
                    // A later nonterminal tail field cannot erase this
                    // candidate's already observed genuine business reason.
                    if key == "finishReason"
                        && candidate_finish_reason(current).is_some()
                        && candidate_finish_reason(candidate).is_none()
                    {
                        continue;
                    }
                    if key == "content"
                        && current.get("content").is_some_and(Value::is_object)
                        && value.is_object()
                    {
                        for (field, value) in value.as_object().unwrap() {
                            if field != "parts" {
                                current["content"][field] = value.clone();
                            }
                        }
                    } else {
                        current[key] = value.clone();
                    }
                }
                if has_parts {
                    current["content"]["parts"] = Value::Array(parts);
                }
            } else {
                accumulated.push(candidate.clone());
            }
        }
        Ok(())
    }

    pub fn finish(self) -> Result<Value, RelayProviderSseError> {
        interpret_gemini_terminal(&self.response)
            .map_err(RelayProviderSseError::ProviderResponseEventCodec)?;
        Ok(self.response)
    }
}
