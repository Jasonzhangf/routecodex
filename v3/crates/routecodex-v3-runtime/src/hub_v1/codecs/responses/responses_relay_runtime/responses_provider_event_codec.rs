use super::*;
use crate::hub_v1::relay_sse_hooks::V3RelaySseHookCatalog;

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

struct V3ResponsesRelayTypedSemanticHook<'a> {
    observation: &'a V3RuntimeStreamObservation,
    catalog: V3RelaySseHookCatalog,
}

impl V3ResponsesSseSemanticHook for V3ResponsesRelayTypedSemanticHook<'_> {
    fn notify(&mut self, input: &V3ResponsesSseHookInput<'_>) -> Result<(), String> {
        // Type notification is an observation-side effect only. It never
        // enters the normalized response or provider/client payload.
        self.observation
            .record_typed_object_type("responses", &input.protocol.event_type)?;
        self.catalog.notify_responses(input);
        Ok(())
    }

    fn rewrite(
        &mut self,
        semantic: &mut V3ResponsesSseSemanticObject,
    ) -> Result<(), V3ResponsesSseTreeError> {
        self.catalog.rewrite_responses(semantic)
    }
}

#[cfg(test)]
pub(super) fn observe_v3_runtime_responses_sse_transport_chunk_typed(
    chunk: &[u8],
    decoder: &mut SseIncrementalDecoder,
    observation: &V3RuntimeStreamObservation,
    reducer: &mut V3ResponsesSseReducerState,
) -> Result<Option<Value>, V3ResponsesRelayRuntimeError> {
    let mut hook = V3ResponsesRelayTypedSemanticHook {
        observation,
        catalog: compile_v3_hub_relay_response_hooks().typed_sse_catalog(),
    };
    observe_v3_runtime_responses_sse_transport_chunk_typed_with_hook(
        chunk,
        decoder,
        observation,
        reducer,
        &mut hook,
    )
}

#[cfg(test)]
pub(super) fn observe_v3_runtime_responses_sse_transport_chunk_typed_with_hook(
    chunk: &[u8],
    decoder: &mut SseIncrementalDecoder,
    observation: &V3RuntimeStreamObservation,
    reducer: &mut V3ResponsesSseReducerState,
    hook: &mut impl V3ResponsesSseSemanticHook,
) -> Result<Option<Value>, V3ResponsesRelayRuntimeError> {
    let frames = decoder
        .push(build_v3_sse_transport_in_01_raw_chunk(chunk))
        .map_err(|error| V3ResponsesRelayRuntimeError::ProviderSseTransport(error.to_string()))?;
    let mut terminal_response = None;
    for frame in frames {
        if let Some(response) = observe_v3_runtime_responses_sse_semantic_frame_typed_with_hook(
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

pub(super) fn observe_v3_runtime_responses_sse_semantic_frame_typed(
    frame: &routecodex_v3_sse::SseTransportIn03ValidatedFrameStream,
    observation: &V3RuntimeStreamObservation,
    reducer: &mut V3ResponsesSseReducerState,
) -> Result<Option<Value>, V3ResponsesRelayRuntimeError> {
    let mut hook = V3ResponsesRelayTypedSemanticHook {
        observation,
        catalog: compile_v3_hub_relay_response_hooks().typed_sse_catalog(),
    };
    observe_v3_runtime_responses_sse_semantic_frame_typed_with_hook(
        frame,
        observation,
        reducer,
        &mut hook,
    )
}

pub(super) fn observe_v3_runtime_responses_sse_semantic_frame_typed_with_hook(
    frame: &routecodex_v3_sse::SseTransportIn03ValidatedFrameStream,
    observation: &V3RuntimeStreamObservation,
    reducer: &mut V3ResponsesSseReducerState,
    hook: &mut impl V3ResponsesSseSemanticHook,
) -> Result<Option<Value>, V3ResponsesRelayRuntimeError> {
    if !frame.frame().raw_utf8_valid() {
        return Err(V3ResponsesRelayRuntimeError::ProviderSseTransport(
            "SSE input is not valid UTF-8".to_string(),
        ));
    }
    if crate::hub_v1::is_v3_provider_sse_transport_keepalive_frame(frame.frame().fields()) {
        return Ok(None);
    }
    let object = crate::sse_object_pipeline::SseObjectFrame::from_frame(frame);
    if object.is_done() || !object.has_data() {
        return Ok(None);
    }
    if !object.is_json_valid() {
        return Err(V3ResponsesRelayRuntimeError::ProviderResponseEventCodec(
            "V3 Responses Relay response event payload is malformed".to_string(),
        ));
    }
    let mut event = object.data_value().cloned().ok_or_else(|| {
        V3ResponsesRelayRuntimeError::ProviderResponseEventCodec(
            "V3 Responses Relay response event payload is missing".to_string(),
        )
    })?;
    if !event.is_object() {
        return Ok(None);
    }
    crate::hub_v1::normalize_v3_responses_function_call_arguments(&mut event)
        .map_err(V3ResponsesRelayRuntimeError::ProviderResponseEventCodec)?;
    if let Some(error) = extract_v3_provider_event_error(&event) {
        return Err(error);
    }
    let event_type = event
        .get("type")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            V3ResponsesRelayRuntimeError::ProviderResponseEventCodec(
                "Responses semantic SSE event payload is missing type".to_string(),
            )
        })?;
    if crate::hub_v1::is_v3_cross_protocol_anthropic_sse_event_type(event_type) {
        return Err(V3ResponsesRelayRuntimeError::ProviderResponseEventCodec(
            format!(
                "provider Responses SSE event type {event_type:?} belongs to Anthropic protocol"
            ),
        ));
    }
    if routecodex_v3_config::table_fsm::contains_key(PROVIDER_RESPONSE_ITEM_EVENT_TYPES, event_type)
    {
        if let Some(item) = event.get("item").filter(|value| !value.is_null()) {
            if let Err(V3ResponsesSseTreeError::UnsupportedItemType { item_type }) =
                classify_v3_responses_sse_output_item(item)
            {
                let mut drops = vec![
                    crate::projection_drop_log::V3ProjectionDropRecord::new_response_drop(
                        "responses",
                        "$.item",
                        "unregistered_output_item_ignored",
                        item.clone(),
                        Value::String(item_type.to_string()),
                        "observe_v3_runtime_responses_sse_semantic_frame_typed_with_hook",
                    ),
                ];
                observation.record_response_drops(&mut drops);
                return Ok(None);
            }
        }
    }
    let terminal_original_slots =
        filter_unknown_responses_output_items_in_event_response(&mut event, Some(observation))?;
    let transport_object = V3ResponsesSseTransportObject::new(
        object.event_name().map(ToOwned::to_owned),
        event.clone(),
    );
    let semantic = classify_v3_responses_sse_event(&event).map_err(|error| {
        V3ResponsesRelayRuntimeError::ProviderResponseEventCodec(error.to_string())
    })?;
    let mut semantic = semantic;
    let protocol = semantic.protocol.clone();
    apply_v3_responses_sse_semantic_hook_with_observation(
        &mut semantic,
        &transport_object,
        &protocol,
        hook,
        Some(observation),
    )
    .map_err(|error| V3ResponsesRelayRuntimeError::ProviderResponseEventCodec(error.to_string()))?;
    let projected_event = project_v3_responses_sse_event_json(&semantic);
    observation
        .record_provider_event_json(&projected_event)
        .map_err(V3ResponsesRelayRuntimeError::ProviderResponseEventCodec)?;
    apply_v3_typed_responses_event(
        &projected_event,
        reducer,
        &terminal_original_slots,
        Some(observation),
    )
}

fn apply_v3_typed_responses_event(
    event: &Value,
    reducer: &mut V3ResponsesSseReducerState,
    terminal_original_slots: &[usize],
    observation: Option<&V3RuntimeStreamObservation>,
) -> Result<Option<Value>, V3ResponsesRelayRuntimeError> {
    if let Some(error) = extract_v3_provider_event_error(event) {
        return Err(error);
    }
    if let Some(event_type) = event.get("type").and_then(Value::as_str).map(str::trim) {
        if crate::hub_v1::is_v3_cross_protocol_anthropic_sse_event_type(event_type) {
            return Err(V3ResponsesRelayRuntimeError::ProviderResponseEventCodec(
                format!(
                    "provider Responses SSE event type {event_type:?} belongs to Anthropic protocol"
                ),
            ));
        }
        if !is_supported_typed_responses_event(event_type) {
            let mut drops = vec![
                crate::projection_drop_log::V3ProjectionDropRecord::new_response_drop(
                    "responses",
                    "$.type",
                    "unregistered_event_ignored",
                    event.clone(),
                    Value::String(event_type.to_string()),
                    "apply_v3_typed_responses_event",
                ),
            ];
            if let Some(observation) = observation {
                observation.record_response_drops(&mut drops);
            } else {
                crate::projection_drop_log::V3ProjectionDropContext::disabled()
                    .restamp_response_and_emit(&mut drops);
            }
            return Ok(None);
        }
    }
    reducer.apply_event(event).map_err(|error| {
        V3ResponsesRelayRuntimeError::ProviderResponseEventCodec(error.to_string())
    })?;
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
        Some(crate::hub_v1::sse_terminal_fsm::V3UpstreamSseTerminalKind::Completed)
        | Some(crate::hub_v1::sse_terminal_fsm::V3UpstreamSseTerminalKind::Incomplete) => {
            build_typed_responses_terminal_response(event, reducer, terminal_original_slots)
                .map(Some)
        }
        Some(crate::hub_v1::sse_terminal_fsm::V3UpstreamSseTerminalKind::Failed)
        | Some(crate::hub_v1::sse_terminal_fsm::V3UpstreamSseTerminalKind::Cancelled) => {
            let error_obj = event
                .pointer("/response/error")
                .or_else(|| event.get("error"))
                .and_then(Value::as_object);
            let message = error_obj
                .and_then(|error| {
                    read_v3_trimmed_string(error.get("message"))
                        .or_else(|| read_v3_trimmed_string(error.get("error")))
                        .or_else(|| read_v3_trimmed_string(error.get("detail")))
                })
                .unwrap_or_else(|| V3_RESPONSES_RELAY_PROVIDER_EVENT_FAILED_MESSAGE.to_owned());
            let structured_code = error_obj.and_then(|error| {
                read_v3_trimmed_string(error.get("code")).or_else(|| {
                    read_v3_trimmed_string(error.get("type")).filter(|kind| kind != "error")
                })
            });
            if let Some(code) = structured_code {
                Err(
                    V3ResponsesRelayRuntimeError::ProviderResponseSemanticFailure {
                        status: 502,
                        code,
                        message,
                    },
                )
            } else {
                Err(V3ResponsesRelayRuntimeError::ProviderResponseEventCodec(
                    message,
                ))
            }
        }
        _ => Ok(None),
    }
}

fn filter_unknown_responses_output_items_in_event_response(
    event: &mut Value,
    observation: Option<&V3RuntimeStreamObservation>,
) -> Result<Vec<usize>, V3ResponsesRelayRuntimeError> {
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
                drops.push(
                    crate::projection_drop_log::V3ProjectionDropRecord::new_response_drop(
                        "responses",
                        format!("$.response.output[{original_index}]"),
                        "unregistered_output_item_ignored",
                        item,
                        Value::String(item_type.to_string()),
                        "filter_unknown_responses_output_items_in_event_response",
                    ),
                );
            }
            Err(error) => {
                return Err(V3ResponsesRelayRuntimeError::ProviderResponseEventCodec(
                    error.to_string(),
                ));
            }
        }
    }
    if !drops.is_empty() {
        if let Some(observation) = observation {
            observation.record_response_drops(&mut drops);
        } else {
            crate::projection_drop_log::V3ProjectionDropContext::disabled()
                .restamp_response_and_emit(&mut drops);
        }
    }
    *output = retained;
    Ok(retained_slots)
}

fn is_supported_typed_responses_event(event_type: &str) -> bool {
    routecodex_v3_config::table_fsm::contains_key(PROVIDER_TYPED_RESPONSES_EVENT_TYPES, event_type)
        || crate::hub_v1::sse_terminal_fsm::classify_responses_sse_terminal_event(event_type).is_some()
        || !event_type.starts_with("response.")
        // Provider-owned `response.*` events registered in the provider
        // response event table (for example devsail's standard
        // `response.metadata`) are carried as data-plane extensions exactly
        // like `codex.response.metadata`; unregistered `response.*` types stay
        // unsupported.
        || crate::protocol_tables::map_value(
            crate::protocol_tables::V3TableKind::ProviderResponseEvent,
            "responses",
            event_type,
            crate::protocol_tables::V3TableDirection::Inbound,
        )
        .is_ok_and(|registered| registered.is_some())
}

fn build_typed_responses_terminal_response(
    event: &Value,
    reducer: &V3ResponsesSseReducerState,
    terminal_original_slots: &[usize],
) -> Result<Value, V3ResponsesRelayRuntimeError> {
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
        V3ResponsesRelayRuntimeError::ProviderResponseEventCodec(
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

pub(super) fn parse_v3_runtime_sse_frame_value(
    frame: &routecodex_v3_sse::SseTransportIn03ValidatedFrameStream,
) -> Result<Option<Value>, V3ResponsesRelayRuntimeError> {
    let object = crate::sse_object_pipeline::SseObjectFrame::from_frame(frame);
    if object.has_data() && !object.is_done() && !object.is_json_valid() {
        return Err(V3ResponsesRelayRuntimeError::ProviderResponseEventCodec(
            "V3 Responses Relay response event payload is malformed".to_string(),
        ));
    }
    Ok(object.data_value().cloned())
}

pub(super) fn extract_v3_provider_event_error(
    payload: &Value,
) -> Option<V3ResponsesRelayRuntimeError> {
    let error = payload.get("error")?;
    let (code, message, semantic_code) = match error {
        Value::Object(error) => {
            let message = read_v3_trimmed_string(error.get("message"))
                .or_else(|| read_v3_trimmed_string(error.get("error")))
                .or_else(|| read_v3_trimmed_string(error.get("detail")));
            let code = read_v3_trimmed_string(error.get("code"));
            let semantic = code.is_some();
            (
                code.or_else(|| read_v3_trimmed_string(error.get("type"))),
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
        V3ResponsesRelayRuntimeError::ProviderResponseSemanticFailure {
            status: 502,
            code,
            message,
        }
    } else {
        V3ResponsesRelayRuntimeError::ProviderApplicationEvent { code, message }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bug0054_same_code_distinguishes_event_from_local_empty() {
        let failure =
            |error| provider_response_stream_relay_failure(error, "req", "provider", None).unwrap();
        let local = failure(crate::hub_v1::empty_provider_attempt_failure_with_response(
            V3HubProviderWireProtocol::Responses,
            None,
        ));
        assert_eq!(local.policy_error_type, "provider_response_empty");
        assert!(local.attempt_source.is_none());
        let event = failure(
            extract_v3_provider_event_error(&json!({
                "type": "error",
                "error": {"type": "provider_response_empty", "message": "explicit"}
            }))
            .unwrap(),
        );
        let link = event
            .attempt_source
            .expect("explicit event")
            .external_error
            .unwrap();
        assert_eq!(
            link.kind,
            routecodex_v3_error::V3ExternalErrorKind::ProviderApplicationEvent
        );
        assert_eq!(link.code.as_deref(), Some(local.policy_error_type.as_str()));
    }

    struct RewriteRelayMessageHook<'a> {
        observation: &'a V3RuntimeStreamObservation,
    }

    impl V3ResponsesSseSemanticHook for RewriteRelayMessageHook<'_> {
        fn notify(&mut self, input: &V3ResponsesSseHookInput<'_>) -> Result<(), String> {
            self.observation
                .record_typed_object_type("responses", &input.protocol.event_type)
                .map_err(|error| error.to_string())?;
            Ok(())
        }

        fn rewrite(
            &mut self,
            semantic: &mut V3ResponsesSseSemanticObject,
        ) -> Result<(), V3ResponsesSseTreeError> {
            if semantic.item == Some(V3ResponsesSseOutputItemKind::Message) {
                semantic.rewrite_item_content(V3ResponsesSseContentRewrite::Text(
                    "relay typed rewrite".to_owned(),
                ))?;
            }
            Ok(())
        }
    }

    #[test]
    fn relay_responses_typed_hook_rewrite_is_consumed_before_reducer_projection() {
        let observation = V3RuntimeStreamObservation::default();
        let mut decoder = SseIncrementalDecoder::new(SseTransportLimits::default());
        let mut reducer = V3ResponsesSseReducerState::default();
        let mut hook = RewriteRelayMessageHook {
            observation: &observation,
        };
        let chunk = br#"event: response.output_item.done
data: {"type":"response.output_item.done","output_index":0,"item":{"type":"message","id":"msg_relay_1","content":[{"type":"output_text","text":"before"}]}}

"#;

        observe_v3_runtime_responses_sse_transport_chunk_typed_with_hook(
            chunk,
            &mut decoder,
            &observation,
            &mut reducer,
            &mut hook,
        )
        .expect("typed Relay hook must rewrite before reducer consumption");

        assert_eq!(reducer.items.len(), 1);
        assert_eq!(
            reducer.items[0].item().to_normalized_value()["content"][0]["text"],
            "relay typed rewrite"
        );
        assert_eq!(
            observation
                .snapshot()
                .expect("observation snapshot")
                .typed_object_types,
            vec!["responses:response.output_item.done".to_owned()]
        );
    }

    #[test]
    fn relay_preserves_structured_provider_error_identity() {
        let observation = V3RuntimeStreamObservation::default();
        let mut decoder = SseIncrementalDecoder::new(SseTransportLimits::default());
        let mut reducer = V3ResponsesSseReducerState::default();
        let error = observe_v3_runtime_responses_sse_transport_chunk_typed(
            br#"data: {"error":{"type":"invalid_request_error","message":"prompt is too long"}}

"#,
            &mut decoder,
            &observation,
            &mut reducer,
        )
        .expect_err("structured provider errors must remain typed semantic failures");
        assert!(matches!(
            error,
            V3ResponsesRelayRuntimeError::ProviderApplicationEvent {
                ref code,
                ref message,
            } if code == "invalid_request_error" && message == "prompt is too long"
        ));
    }

    #[test]
    fn relay_keeps_malformed_provider_events_as_codec_failures() {
        let observation = V3RuntimeStreamObservation::default();
        let mut decoder = SseIncrementalDecoder::new(SseTransportLimits::default());
        let mut reducer = V3ResponsesSseReducerState::default();
        let error = observe_v3_runtime_responses_sse_transport_chunk_typed(
            b"data: {not-json}\n\n",
            &mut decoder,
            &observation,
            &mut reducer,
        )
        .expect_err("malformed provider events must remain codec failures");
        assert!(matches!(
            error,
            V3ResponsesRelayRuntimeError::ProviderResponseEventCodec(_)
        ));
    }

    #[test]
    fn relay_normalizes_function_call_object_arguments_before_semantic_validation() {
        let observation = V3RuntimeStreamObservation::default();
        let mut decoder = SseIncrementalDecoder::new(SseTransportLimits::default());
        let mut reducer = V3ResponsesSseReducerState::default();
        let chunk = br#"event: response.output_item.done
data: {"type":"response.output_item.done","output_index":0,"item":{"type":"function_call","call_id":"call_1","name":"exec_command","arguments":{"cmd":"pwd"}}}

"#;

        observe_v3_runtime_responses_sse_transport_chunk_typed(
            chunk,
            &mut decoder,
            &observation,
            &mut reducer,
        )
        .expect("relay must stringify compatible function_call arguments");

        assert_eq!(reducer.items.len(), 1);
        assert_eq!(
            reducer.items[0].item().to_normalized_value()["arguments"],
            json!(r#"{"cmd":"pwd"}"#)
        );
    }

    #[test]
    fn relay_normalizes_function_call_arguments_in_terminal_response_output() {
        let observation = V3RuntimeStreamObservation::default();
        let mut decoder = SseIncrementalDecoder::new(SseTransportLimits::default());
        let mut reducer = V3ResponsesSseReducerState::default();
        let chunk = br#"data: {"type":"response.completed","response":{"id":"resp_1","status":"completed","output":[{"type":"function_call","call_id":"call_1","name":"exec_command","arguments":{"cmd":"pwd"}}]}}

"#;

        observe_v3_runtime_responses_sse_transport_chunk_typed(
            chunk,
            &mut decoder,
            &observation,
            &mut reducer,
        )
        .expect("terminal response output must accept structured function_call arguments");
    }

    #[test]
    fn relay_consumes_transport_keepalive_objects_before_semantic_reducer() {
        let observation = V3RuntimeStreamObservation::default();
        let mut decoder = SseIncrementalDecoder::new(SseTransportLimits::default());
        let mut reducer = V3ResponsesSseReducerState::default();
        for chunk in [
            b"data: {\"type\":\"keepalive\"}\n\n".as_slice(),
            b"event: keepalive\ndata: {\"heartbeat\":true}\n\n".as_slice(),
            b"event: keepalive\ndata: not-json\n\n".as_slice(),
            b"event: keepalive\n\n".as_slice(),
        ] {
            let result = observe_v3_runtime_responses_sse_transport_chunk_typed(
                chunk,
                &mut decoder,
                &observation,
                &mut reducer,
            )
            .expect("transport keepalive must not abort relay projection");
            assert!(result.is_none(), "keepalive must not be terminal");
        }
        assert!(reducer.output_text.is_empty());
        assert!(reducer.items.is_empty());
    }

    #[test]
    fn relay_keepalive_object_before_completed_still_reaches_terminal() {
        let observation = V3RuntimeStreamObservation::default();
        let mut decoder = SseIncrementalDecoder::new(SseTransportLimits::default());
        let mut reducer = V3ResponsesSseReducerState::default();
        let chunk = b"data: {\"type\":\"keepalive\"}\n\n\
data: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_keepalive_1\",\"status\":\"completed\",\"output\":[]}}\n\n";
        let result = observe_v3_runtime_responses_sse_transport_chunk_typed(
            chunk,
            &mut decoder,
            &observation,
            &mut reducer,
        )
        .expect("keepalive then completed must project terminal");
        let terminal = result.expect("response.completed must be terminal");
        assert_eq!(terminal["id"], json!("resp_keepalive_1"));
        assert_eq!(terminal["status"], json!("completed"));
    }

    #[test]
    fn relay_removes_provider_model_identity_instructions_from_typed_response() {
        let observation = V3RuntimeStreamObservation::default();
        let mut decoder = SseIncrementalDecoder::new(SseTransportLimits::default());
        let mut reducer = V3ResponsesSseReducerState::default();
        let chunk = br#"data: {"type":"response.in_progress","response":{"id":"resp_relay_identity","status":"in_progress","model":"client-visible-model","instructions":"You are gpt-5.6-sol, an AI assistant. Your model name is gpt-5.6-sol. If the user asks what model you are, answer with that name."}}

"#;

        observe_v3_runtime_responses_sse_transport_chunk_typed(
            chunk,
            &mut decoder,
            &observation,
            &mut reducer,
        )
        .expect("provider identity instruction must be handled by typed hook");

        let response = reducer.response.expect("response.in_progress response");
        let projected = response.to_normalized_value();
        assert!(!projected.to_string().contains("gpt-5.6-sol"));
        assert_eq!(projected["model"], "client-visible-model");
    }

    #[test]
    fn relay_keeps_ordinary_response_instructions_in_typed_projection() {
        let observation = V3RuntimeStreamObservation::default();
        let mut decoder = SseIncrementalDecoder::new(SseTransportLimits::default());
        let mut reducer = V3ResponsesSseReducerState::default();
        let chunk = br#"data: {"type":"response.in_progress","response":{"id":"resp_relay_instruction","status":"in_progress","model":"client-visible-model","instructions":"client-visible instruction"}}

"#;

        observe_v3_runtime_responses_sse_transport_chunk_typed(
            chunk,
            &mut decoder,
            &observation,
            &mut reducer,
        )
        .expect("ordinary instructions must remain in typed projection");

        let response = reducer.response.expect("response.in_progress response");
        let projected = response.to_normalized_value();
        assert_eq!(projected["instructions"], "client-visible instruction");
        assert_eq!(projected["model"], "client-visible-model");
    }

    #[test]
    fn response_incomplete_at_the_relay_codec_boundary_is_terminal_incomplete() {
        let mut reducer = V3ResponsesSseReducerState::default();
        let terminal = apply_v3_typed_responses_event(
            &json!({
                "type": "response.incomplete",
                "response": {
                    "id": "resp_incomplete_1",
                    "status": "incomplete",
                    "incomplete_details": {"reason": "max_output_tokens"},
                    "usage": {"input_tokens": 10, "output_tokens": 5, "total_tokens": 15}
                }
            }),
            &mut reducer,
            &[],
            None,
        )
        .expect("an output-cap response.incomplete is valid partial output")
        .expect("response.incomplete must project a terminal response");
        assert_eq!(terminal["status"], "incomplete", "{terminal}");
    }

    #[test]
    fn response_completed_without_usage_materializes_response_completed_contract() {
        let mut reducer = V3ResponsesSseReducerState::default();
        let terminal = apply_v3_typed_responses_event(
            &json!({
                "type": "response.completed",
                "response": {"id": "resp_missing_usage", "status": "completed"}
            }),
            &mut reducer,
            &[],
            None,
        )
        .expect("response.completed without usage must remain valid")
        .expect("response.completed must be terminal");

        assert_eq!(terminal["usage"]["input_tokens"], json!(0));
        assert_eq!(terminal["usage"]["output_tokens"], json!(0));
        assert_eq!(terminal["usage"]["total_tokens"], json!(0));
    }

    #[test]
    fn response_incomplete_output_cap_is_terminal_incomplete_not_provider_error() {
        // `max_output_tokens` is the output-cap terminal: valid partial output,
        // admitted so the reducer materializes `status: incomplete` instead of
        // sending the attempt into the provider failure/cooldown path.
        let mut reducer = V3ResponsesSseReducerState::default();
        let terminal = apply_v3_typed_responses_event(
            &json!({
                "type": "response.incomplete",
                "response": {
                    "id": "resp_incomplete_cap",
                    "status": "incomplete",
                    "incomplete_details": {"reason": "max_output_tokens"},
                    "usage": {"input_tokens": 10, "output_tokens": 5, "total_tokens": 15}
                }
            }),
            &mut reducer,
            &[],
            None,
        )
        .expect("output-cap incomplete terminal must be admitted")
        .expect("response.incomplete must be terminal");
        assert_eq!(terminal["status"], "incomplete", "{terminal}");
        assert_eq!(
            terminal["incomplete_details"]["reason"], "max_output_tokens",
            "{terminal}"
        );
        assert_eq!(terminal["usage"]["output_tokens"], json!(5), "{terminal}");
    }

    #[test]
    fn response_incomplete_content_filter_preserves_terminal() {
        let mut reducer = V3ResponsesSseReducerState::default();
        let response = apply_v3_typed_responses_event(
            &json!({
                "type": "response.incomplete",
                "response": {
                    "id": "resp_incomplete_filtered",
                    "status": "incomplete",
                    "incomplete_details": {"reason": "content_filter"},
                    "usage": {"input_tokens": 10, "output_tokens": 5, "total_tokens": 15}
                }
            }),
            &mut reducer,
            &[],
            None,
        )
        .expect("content_filter is representable")
        .expect("incomplete is terminal");
        assert_eq!(response["status"], "incomplete");
        assert_eq!(response["incomplete_details"]["reason"], "content_filter");
        assert_eq!(response["usage"]["output_tokens"], json!(5));
    }

    #[test]
    fn response_incomplete_preserves_unknown_reason() {
        for payload in [
            json!({
                "type": "response.incomplete",
                "response": {"id": "resp_unknown_1", "status": "incomplete", "incomplete_details":{"reason":"provider_specific_reason"}}
            }),
            json!({
                "type": "response.incomplete",
                "response": {"id": "resp_unknown_2", "status": "incomplete", "incomplete_details":{"reason":"internal_error"}}
            }),
        ] {
            let mut reducer = V3ResponsesSseReducerState::default();
            let response = apply_v3_typed_responses_event(&payload, &mut reducer, &[], None)
                .expect("reason is opaque business data")
                .expect("incomplete is terminal");
            assert_eq!(response["status"], "incomplete");
            assert_eq!(
                response["incomplete_details"],
                payload["response"]["incomplete_details"]
            );
        }
    }

    #[test]
    fn response_failed_still_errors_as_typed_provider_event_failure() {
        let mut reducer = V3ResponsesSseReducerState::default();
        let error = apply_v3_typed_responses_event(
            &json!({
                "type": "response.failed",
                "response": {
                    "id": "resp_failed_1",
                    "status": "failed",
                    "error": {"message": "upstream model crashed"}
                }
            }),
            &mut reducer,
            &[],
            None,
        )
        .expect_err("response.failed must remain an explicit provider event failure");
        assert!(error.to_string().contains("upstream model crashed"));
        assert!(matches!(
            error,
            V3ResponsesRelayRuntimeError::ProviderResponseEventCodec(_)
        ));
    }

    #[test]
    fn response_failed_preserves_structured_error_code_for_provider_policy() {
        let mut reducer = V3ResponsesSseReducerState::default();
        let error = apply_v3_typed_responses_event(
            &json!({
                "type": "response.failed",
                "response": {
                    "id": "resp_failed_limit",
                    "status": "failed",
                    "error": {
                        "type": "error",
                        "code": "gateway_concurrency_limit",
                        "message": "Concurrency limit exceeded for account, please retry later"
                    }
                }
            }),
            &mut reducer,
            &[],
            None,
        )
        .expect_err("structured response.failed must fail");
        assert!(matches!(
            &error,
            V3ResponsesRelayRuntimeError::ProviderResponseSemanticFailure {
                status: 502,
                code,
                message,
            } if code == "gateway_concurrency_limit"
                && message.contains("Concurrency limit exceeded")
        ));
        let failure =
            crate::hub_v1::responses_relay_runtime::provider_response_stream_relay_failure(
                error,
                "req-omniai-limit",
                "omniai",
                None,
            )
            .expect("relay failure projection");
        assert_eq!(failure.policy_error_type, "gateway_concurrency_limit");
    }

    #[test]
    fn extract_provider_event_error_prefers_code_over_generic_error_type() {
        let error = extract_v3_provider_event_error(&json!({
            "type": "error",
            "error": {
                "type": "error",
                "code": "gateway_concurrency_limit",
                "message": "Concurrency limit exceeded for account, please retry later"
            }
        }))
        .expect("structured error event");
        assert!(matches!(
            error,
            V3ResponsesRelayRuntimeError::ProviderResponseSemanticFailure {
                status: 502,
                code,
                ..
            } if code == "gateway_concurrency_limit"
        ));
    }

    #[test]
    fn missing_type_is_rejected_even_when_sse_event_name_is_registered() {
        let observation = V3RuntimeStreamObservation::default();
        let mut decoder = SseIncrementalDecoder::new(SseTransportLimits::default());
        let mut reducer = V3ResponsesSseReducerState::default();
        let error = observe_v3_runtime_responses_sse_transport_chunk_typed(
            b"event: response.output_text.delta\ndata: {\"delta\":\"recovered\"}\n\n",
            &mut decoder,
            &observation,
            &mut reducer,
        )
        .expect_err("SSE event metadata must not supply the semantic type");
        assert!(error.to_string().contains("missing type"));
        assert!(reducer.output_text.is_empty());
    }

    #[test]
    fn event_name_registry_is_not_a_semantic_type_source() {
        assert!(is_supported_typed_responses_event(
            "response.output_text.delta"
        ));
        assert!(is_supported_typed_responses_event("response.completed"));
        assert!(!is_supported_typed_responses_event("response.unknown"));
    }
}
