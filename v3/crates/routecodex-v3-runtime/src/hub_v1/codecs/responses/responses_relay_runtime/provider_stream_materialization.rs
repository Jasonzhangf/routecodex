use super::*;
use crate::hub_v1::anthropic_sse_tree::{V3AnthropicSseReducerState, V3AnthropicSseTreeError};
use crate::hub_v1::gemini_terminal_semantics::{
    candidate_finish_reason, interpret_gemini_terminal,
};
use crate::hub_v1::relay_sse_hooks::V3RelaySseHookCatalog;
use crate::hub_v1::SseStreamTransducer;

pub(super) async fn build_v3_hub_resp_inbound_02_from_responses_provider_stream_events(
    mut provider: routecodex_v3_provider_responses::V3ProviderSseStream,
    observation: &V3RuntimeStreamObservation,
) -> Result<Value, V3ResponsesRelayRuntimeError> {
    use futures_util::StreamExt;

    let _owner = V3_RESPONSES_RELAY_PROVIDER_EVENT_CODEC_OWNER;
    let mut decoder = SseStreamTransducer::new(
        V3HubEntryProtocol::Responses,
        V3HubProviderWireProtocol::Responses,
        false,
    );
    let mut terminal_response: Option<Value> = None;
    let mut reducer = V3ResponsesSseReducerState::default();
    while let Some(chunk) = provider.next().await {
        let chunk = chunk?;
        for frame in decoder.push_bytes(chunk).map_err(|error| {
            V3ResponsesRelayRuntimeError::ProviderSseTransport(error.to_string())
        })? {
            if let Some(response) = observe_v3_runtime_responses_sse_semantic_frame_typed(
                &frame,
                observation,
                &mut reducer,
            )? {
                terminal_response = Some(response);
                decoder.terminal_seen = true;
                break;
            }
        }
        if decoder.terminal_seen {
            break;
        }
    }
    if terminal_response.is_none() {
        finish_v3_responses_provider_sse_decoder_typed(decoder, observation, &mut reducer)?;
    }
    terminal_response.ok_or_else(|| {
        V3ResponsesRelayRuntimeError::ProviderResponseEventCodec(
            V3_RESPONSES_RELAY_PROVIDER_EVENT_EOF_WITHOUT_TERMINAL_MESSAGE.to_string(),
        )
    })
}

fn finish_v3_responses_provider_sse_decoder_typed(
    decoder: SseStreamTransducer,
    observation: &V3RuntimeStreamObservation,
    reducer: &mut V3ResponsesSseReducerState,
) -> Result<(), V3ResponsesRelayRuntimeError> {
    let trailing = match decoder.finish_with_trailing_frame() {
        Ok(trailing) => trailing,
        Err(error) => {
            return Err(V3ResponsesRelayRuntimeError::ProviderSseTransport(
                error.to_string(),
            ))
        }
    };
    let Some(trailing) = trailing else {
        return Ok(());
    };
    if !trailing.frame().raw_utf8_valid() {
        return Err(V3ResponsesRelayRuntimeError::ProviderSseTransport(
            "SSE input is not valid UTF-8".to_string(),
        ));
    }
    let object = crate::sse_object_pipeline::SseObjectFrame::from_frame(&trailing);
    if !object.has_data() || object.is_done() {
        return Err(V3ResponsesRelayRuntimeError::ProviderSseTransport(
            "SSE stream ended before the final frame delimiter".to_string(),
        ));
    }
    if object.is_json_valid() {
        return Err(V3ResponsesRelayRuntimeError::ProviderSseTransport(
            "SSE stream ended before the final frame delimiter".to_string(),
        ));
    }
    observe_v3_runtime_responses_sse_semantic_frame_typed(&trailing, observation, reducer)
        .map(|_| ())
}

pub async fn materialize_v3_responses_provider_sse_as_canonical_response(
    provider: routecodex_v3_provider_responses::V3ProviderSseStream,
) -> Result<Value, V3ResponsesRelayRuntimeError> {
    materialize_v3_provider_sse_as_canonical_response(
        V3HubProviderWireProtocol::Responses,
        provider,
    )
    .await
}

pub async fn materialize_v3_provider_sse_as_canonical_response(
    provider_protocol: V3HubProviderWireProtocol,
    provider: routecodex_v3_provider_responses::V3ProviderSseStream,
) -> Result<Value, V3ResponsesRelayRuntimeError> {
    build_v3_hub_resp_inbound_02_from_provider_stream_events_for_protocol(
        provider_protocol,
        provider,
        &V3RuntimeStreamObservation::default(),
    )
    .await
}

pub(crate) async fn materialize_v3_provider_sse_as_canonical_response_with_observation(
    entry_protocol: V3HubEntryProtocol,
    provider_protocol: V3HubProviderWireProtocol,
    provider: routecodex_v3_provider_responses::V3ProviderSseStream,
    observation: &V3RuntimeStreamObservation,
) -> Result<Value, V3ResponsesRelayRuntimeError> {
    let mut anthropic_context = V3AnthropicResponsesProjectionContext::default()
        .with_projection_drop_context(observation.projection_drop_context().clone());
    if entry_protocol == V3HubEntryProtocol::Anthropic {
        anthropic_context = anthropic_context.with_native_search_blocks();
    }
    build_v3_hub_resp_inbound_02_from_provider_stream_events_for_protocol_with_context(
        provider_protocol,
        provider,
        observation,
        &anthropic_context,
    )
    .await
}

pub(super) async fn build_v3_hub_resp_inbound_02_from_provider_stream_events_for_protocol(
    provider_protocol: V3HubProviderWireProtocol,
    provider: routecodex_v3_provider_responses::V3ProviderSseStream,
    observation: &V3RuntimeStreamObservation,
) -> Result<Value, V3ResponsesRelayRuntimeError> {
    build_v3_hub_resp_inbound_02_from_provider_stream_events_for_protocol_with_context(
        provider_protocol,
        provider,
        observation,
        &V3AnthropicResponsesProjectionContext::default(),
    )
    .await
}

pub(super) async fn build_v3_hub_resp_inbound_02_from_provider_stream_events_for_protocol_with_context(
    provider_protocol: V3HubProviderWireProtocol,
    mut provider: routecodex_v3_provider_responses::V3ProviderSseStream,
    observation: &V3RuntimeStreamObservation,
    anthropic_context: &V3AnthropicResponsesProjectionContext,
) -> Result<Value, V3ResponsesRelayRuntimeError> {
    // upstream 200 + body 0 字节（如 glmrelay_anthropic / glmrelay_openai 在
    // /v1/responses 上声明 text/event-stream 但不发帧）：先把 stream 的第一个
    // chunk 抽出判定；零 chunk 必须在 contract 边界区分成 ProviderResponseEmpty，
    // 而不是走 codec EOF-WITHOUT-TERMINAL，避免被误归类为协议缺陷，并允许
    // Error05 policy 把它当 provider_runtime_error 立即切 provider。
    let Some(first_chunk) = futures_util::StreamExt::next(&mut provider).await else {
        let provider_id = format!("{provider_protocol:?}");
        return Err(V3ResponsesRelayRuntimeError::ProviderResponseEmpty { provider_id });
    };
    let replayed = merge_first_chunk_back_into_provider_stream(first_chunk, provider);
    let response = match provider_protocol {
        V3HubProviderWireProtocol::Responses => {
            build_v3_hub_resp_inbound_02_from_responses_provider_stream_events(
                replayed,
                observation,
            )
            .await?
        }
        V3HubProviderWireProtocol::OpenAiChat => {
            let mut hook = V3OpenAiChatMaterializationHook {
                observation,
                catalog: compile_v3_hub_relay_response_hooks().typed_sse_catalog(),
            };
            build_v3_hub_resp_inbound_02_from_openai_chat_provider_stream_events_with_hook(
                replayed,
                observation,
                &mut hook,
            )
            .await?
        }
        V3HubProviderWireProtocol::Anthropic => {
            build_v3_hub_resp_inbound_02_from_anthropic_provider_stream_events_with_context(
                replayed,
                observation,
                anthropic_context,
            )
            .await?
        }
        V3HubProviderWireProtocol::Gemini => {
            materialize_gemini_provider_events(replayed, observation).await?
        }
        V3HubProviderWireProtocol::OpenAiImages => {
            return Err(V3ResponsesRelayRuntimeError::Target(
                "openai_images is Direct-only and cannot enter SSE Relay materialization"
                    .to_string(),
            ));
        }
    };
    // Complete-attempt success acceptance: a fully materialized attempt that
    // carries no deliverable business content is an internal 502 for the Error
    // chain, never a normal empty completion. The judgment is shared across
    // protocols and reads the whole accumulated response, not the last frame.
    // An Anthropic attempt is materialized into the canonical Responses shape
    // before this judgment, which consumes the native `stop_reason`. The source
    // protocol keeps a provider-declared output-cap truncation deliverable.
    let semantic_protocol = if provider_protocol == V3HubProviderWireProtocol::Anthropic {
        V3HubProviderWireProtocol::Responses
    } else {
        provider_protocol
    };
    let has_business_content =
        crate::hub_v1::v3_provider_attempt_has_deliverable_business_content_for_source(
            provider_protocol,
            semantic_protocol,
            &response,
        ) || (provider_protocol == V3HubProviderWireProtocol::Anthropic
            && anthropic_context.preserves_native_search_blocks()
            && crate::hub_v1::anthropic_response_has_native_search_result(&response));
    if !has_business_content {
        return Err(crate::hub_v1::empty_provider_attempt_failure_with_response(
            provider_protocol,
            Some(&response),
        ));
    }
    Ok(response)
}

async fn materialize_gemini_provider_events(
    mut provider: routecodex_v3_provider_responses::V3ProviderSseStream,
    observation: &V3RuntimeStreamObservation,
) -> Result<Value, V3ResponsesRelayRuntimeError> {
    use futures_util::StreamExt;
    let mut decoder = SseStreamTransducer::new(
        V3HubEntryProtocol::Responses,
        V3HubProviderWireProtocol::Gemini,
        false,
    );
    let mut response = Value::Object(serde_json::Map::new());
    // A Gemini attempt may stream several candidates. Each candidate index
    // keeps its own terminal, so a terminal for one candidate can never
    // truncate later candidate content, usage or an error frame.
    while let Some(chunk) = provider.next().await {
        let frames = decoder.push_bytes(chunk?).map_err(|error| {
            V3ResponsesRelayRuntimeError::ProviderSseTransport(error.to_string())
        })?;
        for frame in frames {
            let Some(data) = parse_v3_runtime_sse_frame_fields(&frame)? else {
                continue;
            };
            let event: Value = serde_json::from_str(&data).map_err(|error| {
                V3ResponsesRelayRuntimeError::ProviderResponseEventCodec(error.to_string())
            })?;
            if let Some(error) = extract_v3_provider_event_error(&event) {
                return Err(error);
            }
            observation
                .record_provider_event_json(&event)
                .map_err(V3ResponsesRelayRuntimeError::ProviderResponseEventCodec)?;
            let event_row = event.as_object().ok_or_else(|| {
                V3ResponsesRelayRuntimeError::ProviderResponseEventCodec(
                    "Gemini event must be an object".into(),
                )
            })?;
            for (key, value) in event_row {
                if key != "candidates" {
                    response[key] = value.clone();
                }
            }
            let Some(candidates) = event.get("candidates").and_then(Value::as_array) else {
                continue;
            };
            if response
                .get("candidates")
                .and_then(Value::as_array)
                .is_none()
            {
                response["candidates"] = Value::Array(Vec::new());
            }
            for (ordinal, candidate) in candidates.iter().enumerate() {
                let index = candidate
                    .get("index")
                    .and_then(Value::as_u64)
                    .unwrap_or(ordinal as u64);
                let accumulated = response["candidates"].as_array_mut().unwrap();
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
                        V3ResponsesRelayRuntimeError::ProviderResponseEventCodec(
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
        }
    }
    decoder
        .finish()
        .map_err(|error| V3ResponsesRelayRuntimeError::ProviderSseTransport(error.to_string()))?;
    interpret_gemini_terminal(&response)
        .map_err(V3ResponsesRelayRuntimeError::ProviderResponseEventCodec)?;
    Ok(response)
}

fn merge_first_chunk_back_into_provider_stream(
    first_chunk: Result<bytes::Bytes, routecodex_v3_provider_responses::V3ProviderError>,
    tail: routecodex_v3_provider_responses::V3ProviderSseStream,
) -> routecodex_v3_provider_responses::V3ProviderSseStream {
    use futures_util::stream;
    let head = stream::once(async move { first_chunk });
    Box::pin(head.chain(tail))
}

pub(crate) async fn build_v3_hub_resp_inbound_02_from_anthropic_provider_stream_events_with_context(
    mut provider: routecodex_v3_provider_responses::V3ProviderSseStream,
    observation: &V3RuntimeStreamObservation,
    anthropic_context: &V3AnthropicResponsesProjectionContext,
) -> Result<Value, V3ResponsesRelayRuntimeError> {
    use futures_util::StreamExt;

    let _owner = V3_RESPONSES_RELAY_PROVIDER_EVENT_CODEC_OWNER;
    let mut decoder = SseStreamTransducer::new(
        V3HubEntryProtocol::Responses,
        V3HubProviderWireProtocol::Anthropic,
        false,
    );
    let mut typed_state = V3AnthropicSseReducerState::default();
    while let Some(chunk) = provider.next().await {
        let chunk = chunk?;
        let frames = decoder.push_bytes(chunk).map_err(|error| {
            V3ResponsesRelayRuntimeError::ProviderSseTransport(error.to_string())
        })?;
        for frame in frames {
            let Some(data) = parse_v3_runtime_sse_frame_fields(&frame)? else {
                continue;
            };
            if data == "[DONE]" {
                if !typed_state.is_message_stop() {
                    return Err(V3ResponsesRelayRuntimeError::ProviderResponseEventCodec(
                        "Anthropic provider event stream emitted [DONE] before message_stop"
                            .to_string(),
                    ));
                }
                decoder.done_seen = true;
                continue;
            }
            if decoder.done_seen || typed_state.is_message_stop() {
                return Err(V3ResponsesRelayRuntimeError::ProviderResponseEventCodec(
                    "Anthropic provider event stream emitted data after message_stop".to_string(),
                ));
            }
            let event: Value = serde_json::from_str(&data).map_err(|error| {
                V3ResponsesRelayRuntimeError::ProviderResponseEventCodec(format!(
                    "Anthropic provider event stream event is malformed: {error}"
                ))
            })?;
            if let Some(error) = extract_v3_provider_event_error(&event) {
                return Err(error);
            }
            typed_state.apply_event(&event).map_err(|error| {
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
                V3ResponsesRelayRuntimeError::ProviderResponseEventCodec(message)
            })?;
            let event_type = event
                .get("type")
                .and_then(Value::as_str)
                .unwrap_or_default();
            observation
                .record_typed_object_type("anthropic", event_type)
                .map_err(V3ResponsesRelayRuntimeError::ProviderResponseEventCodec)?;
            crate::hub_v1::validate_v3_anthropic_provider_response_payload(
                &event,
                V3HubProviderWireProtocol::Anthropic,
                V3HubTransportIntent::Sse,
            )
            .map_err(|error| {
                V3ResponsesRelayRuntimeError::ProviderResponseEventCodec(error.to_string())
            })?;
            if typed_state.is_message_stop() {
                decoder.terminal_seen = true;
                break;
            }
        }
        if decoder.terminal_seen {
            break;
        }
    }
    if !decoder.terminal_seen {
        decoder.finish().map_err(|error| {
            V3ResponsesRelayRuntimeError::ProviderSseTransport(error.to_string())
        })?;
    }
    if !typed_state.is_message_stop() {
        return Err(V3ResponsesRelayRuntimeError::ProviderResponseEventCodec(
            "Anthropic provider event stream ended without message_stop".to_string(),
        ));
    }
    let anthropic_message = typed_state.to_message_value().map_err(|error| {
        let message = match error {
            V3AnthropicSseTreeError::MalformedToolInput => {
                "Anthropic provider event stream input_json_delta is malformed".to_owned()
            }
            other => other.to_string(),
        };
        V3ResponsesRelayRuntimeError::ProviderResponseEventCodec(message)
    })?;
    observation
        .record_provider_event_json(&anthropic_message)
        .map_err(V3ResponsesRelayRuntimeError::ProviderResponseEventCodec)?;
    let response = project_v3_anthropic_message_as_responses_response_with_context(
        &anthropic_message,
        anthropic_context,
    )
    .map_err(|error| V3ResponsesRelayRuntimeError::ProviderResponseProjection(error.to_string()))?;
    observation
        .record_provider_event_json(&response)
        .map_err(V3ResponsesRelayRuntimeError::ProviderResponseEventCodec)?;
    Ok(response)
}

struct V3OpenAiChatMaterializationHook<'a> {
    observation: &'a V3RuntimeStreamObservation,
    catalog: V3RelaySseHookCatalog,
}

impl V3OpenAiChatSseSemanticHook for V3OpenAiChatMaterializationHook<'_> {
    fn notify(&mut self, input: &V3OpenAiChatSseHookInput<'_>) -> Result<(), String> {
        self.observation
            .record_typed_object_type("openai_chat", &input.protocol.object)?;
        self.catalog.notify_chat(input);
        Ok(())
    }

    fn rewrite(
        &mut self,
        semantic: &mut V3OpenAiChatSseSemanticObject,
    ) -> Result<(), V3OpenAiChatSseTreeError> {
        self.catalog.rewrite_chat(semantic)
    }
}

#[cfg(test)]
pub(super) async fn build_v3_hub_resp_inbound_02_from_openai_chat_provider_stream_events(
    provider: routecodex_v3_provider_responses::V3ProviderSseStream,
    observation: &V3RuntimeStreamObservation,
) -> Result<Value, V3ResponsesRelayRuntimeError> {
    let mut hook = V3OpenAiChatMaterializationHook {
        observation,
        catalog: compile_v3_hub_relay_response_hooks().typed_sse_catalog(),
    };
    build_v3_hub_resp_inbound_02_from_openai_chat_provider_stream_events_with_hook(
        provider,
        observation,
        &mut hook,
    )
    .await
}

pub(super) async fn build_v3_hub_resp_inbound_02_from_openai_chat_provider_stream_events_with_hook(
    mut provider: routecodex_v3_provider_responses::V3ProviderSseStream,
    observation: &V3RuntimeStreamObservation,
    hook: &mut impl V3OpenAiChatSseSemanticHook,
) -> Result<Value, V3ResponsesRelayRuntimeError> {
    use futures_util::StreamExt;

    let _owner = V3_RESPONSES_RELAY_PROVIDER_EVENT_CODEC_OWNER;
    let mut decoder = SseStreamTransducer::new(
        V3HubEntryProtocol::Responses,
        V3HubProviderWireProtocol::OpenAiChat,
        false,
    );
    let mut reducer = V3OpenAiChatSseReducerState::default();
    let mut terminal_usage_closeout_seen = false;
    let mut stop_after_terminal = false;

    while let Some(chunk) = provider.next().await {
        let chunk = match chunk {
            Ok(chunk) => chunk,
            Err(_) if decoder.terminal_seen => break,
            Err(error) => return Err(error.into()),
        };
        let frames = decoder.push_bytes(chunk).map_err(|error| {
            V3ResponsesRelayRuntimeError::ProviderSseTransport(error.to_string())
        })?;
        for frame in frames {
            let object = crate::sse_object_pipeline::SseObjectFrame::from_frame(&frame);
            if !object.has_data() {
                continue;
            }
            if object.is_done() {
                // `[DONE]` is transport closeout, not semantic terminality. If
                // the gateway omitted finish_reason, the existing clean-EOF
                // materialization below decides whether the accumulated output
                // is a valid completion or must fail closed.
                decoder.done_seen = true;
                continue;
            }
            if !object.is_json_valid() {
                if decoder.terminal_seen {
                    stop_after_terminal = true;
                    break;
                }
                return Err(V3ResponsesRelayRuntimeError::ProviderResponseEventCodec(
                    "OpenAI Chat provider event stream event is malformed".to_string(),
                ));
            }
            let event = object.data_value().cloned().ok_or_else(|| {
                V3ResponsesRelayRuntimeError::ProviderResponseEventCodec(
                    "OpenAI Chat provider event stream event is missing".to_string(),
                )
            })?;
            if !event.is_object() {
                if decoder.terminal_seen {
                    stop_after_terminal = true;
                    break;
                }
                continue;
            }
            if decoder.done_seen {
                if is_v3_openai_chat_ping_tail_frame(
                    &serde_json::to_string(&event).unwrap_or_default(),
                ) {
                    continue;
                }
                if decoder.terminal_seen {
                    stop_after_terminal = true;
                    break;
                }
                return Err(V3ResponsesRelayRuntimeError::ProviderResponseEventCodec(
                    "OpenAI Chat provider event stream emitted data after [DONE]".to_string(),
                ));
            }
            if decoder.terminal_seen
                && !is_v3_openai_chat_empty_sse_tail_sentinel(&event)
                && !is_v3_openai_chat_usage_closeout_frame(&event)
            {
                stop_after_terminal = true;
                break;
            }
            if let Some(error) = extract_v3_provider_event_error(&event) {
                return Err(error);
            }
            if let Some(message) = openai_chat_provider_network_error_message(&event) {
                return Err(
                    V3ResponsesRelayRuntimeError::ProviderResponseSemanticFailure {
                        status: 502,
                        code: "network_error".to_owned(),
                        message,
                    },
                );
            }
            if decoder.terminal_seen && is_v3_openai_chat_empty_sse_tail_sentinel(&event) {
                continue;
            }
            validate_v3_openai_chat_provider_response_payload(
                &event,
                V3HubProviderWireProtocol::OpenAiChat,
                V3HubTransportIntent::Sse,
            )
            .map_err(|error| {
                V3ResponsesRelayRuntimeError::ProviderResponseEventCodec(error.to_string())
            })?;
            let transport = V3OpenAiChatSseTransportObject::new(
                object.event_name().map(ToOwned::to_owned),
                event.clone(),
            );
            let protocol =
                V3OpenAiChatSseProtocolMetadata::from_chunk(&event).map_err(|error| {
                    V3ResponsesRelayRuntimeError::ProviderResponseEventCodec(error.to_string())
                })?;
            let mut semantic = classify_v3_openai_chat_sse_chunk(&event).map_err(|error| {
                V3ResponsesRelayRuntimeError::ProviderResponseEventCodec(error.to_string())
            })?;
            apply_v3_openai_chat_sse_semantic_hook_with_observation(
                &mut semantic,
                &transport,
                &protocol,
                hook,
                Some(observation),
            )
            .map_err(|error| {
                V3ResponsesRelayRuntimeError::ProviderResponseEventCodec(error.to_string())
            })?;
            let projected = project_v3_openai_chat_sse_chunk_json(&semantic);
            observation
                .record_provider_event_json(&projected)
                .map_err(V3ResponsesRelayRuntimeError::ProviderResponseEventCodec)?;
            reducer.apply_chunk(&projected).map_err(|error| {
                V3ResponsesRelayRuntimeError::ProviderResponseEventCodec(error.to_string())
            })?;
            if decoder.terminal_seen && is_v3_openai_chat_usage_closeout_frame(&projected) {
                terminal_usage_closeout_seen = true;
            }
            decoder.terminal_seen = reducer.phase.is_terminal();
        }
        if (decoder.terminal_seen && (terminal_usage_closeout_seen || decoder.done_seen))
            || stop_after_terminal
        {
            break;
        }
    }
    if !decoder.terminal_seen && !stop_after_terminal {
        std::mem::take(&mut decoder).finish().map_err(|error| {
            V3ResponsesRelayRuntimeError::ProviderSseTransport(error.to_string())
        })?;
    }
    if !decoder.terminal_seen {
        return Err(V3ResponsesRelayRuntimeError::ProviderResponseEventCodec(
            "OpenAI Chat provider stream reached EOF without a semantic terminal".to_string(),
        ));
    }
    reducer.materialize_completion().map_err(|error| {
        V3ResponsesRelayRuntimeError::ProviderResponseEventCodec(error.to_string())
    })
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

pub(super) fn read_v3_trimmed_string(value: Option<&Value>) -> Option<String> {
    value
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

#[cfg(test)]
#[path = "provider_stream_materialization_tests.rs"]
mod tests;
