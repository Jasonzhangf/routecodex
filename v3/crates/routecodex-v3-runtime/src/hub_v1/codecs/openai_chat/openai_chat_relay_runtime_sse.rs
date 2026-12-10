fn project_sse_event_payload(
    request_id: &str,
    session_id: Option<&str>,
    payload: Value,
    compatibility_profile: Option<&str>,
    retain_response_cipher: bool,
    expected_model_id: &str,
    response_control: &V3RuntimeStreamObservation,
) -> Result<Value, V3OpenAiChatRelayRuntimeError> {
    let mut trace = Vec::new();
    let result = project_json_response(
        Some(request_id),
        session_id,
        payload,
        V3HubProviderWireProtocol::OpenAiChat,
        &Value::Null,
        V3HubTransportIntent::Sse,
        &mut trace,
        compatibility_profile,
        retain_response_cipher,
        false,
        expected_model_id,
        false,
        &super::resp_chat_process_03_governed::V3HubRelaySerializedToolContext::default(),
        None,
    );
    if let Err(V3OpenAiChatRelayRuntimeError::Response(error)) = &result {
        response_control
            .record_response_governance_failure(error.clone())
            .map_err(V3OpenAiChatRelayRuntimeError::Target)?;
    }
    result
}

struct AnthropicChatSseUnfoldState {
    provider: routecodex_v3_provider_responses::V3ProviderSseStream,
    decoder: routecodex_v3_sse::SseIncrementalDecoder,
    transducer: V3OpenAiChatAnthropicSseTransducer,
    pending: VecDeque<(Vec<u8>, bool)>,
    done_seen: bool,
    finished: bool,
    compatibility_profile: Option<String>,
    retain_response_cipher: bool,
    provider_outcome: super::relay_runtime_shared::V3RelaySseProviderOutcome,
}

/// Anthropic wire SSE stream -> responses canonical -> OpenAI Chat SSE 事件流
/// （chat 入口 outbound 投影；SSE 仅负责 framing，语义转换走 canonical）。
fn project_anthropic_sse_as_openai_chat_stream(
    request_id: String,
    session_id: String,
    stream: routecodex_v3_provider_responses::V3ProviderSseStream,
    compatibility_profile: Option<String>,
    retain_response_cipher: bool,
    _tool_thinking_enabled: bool,
    _stream_observation: V3RuntimeStreamObservation,
    provider_outcome: super::relay_runtime_shared::V3RelaySseProviderOutcome,
) -> V3RelayProjectedSseStream {
    use futures_util::StreamExt;
    let state = AnthropicChatSseUnfoldState {
        provider: stream,
        decoder: routecodex_v3_sse::SseIncrementalDecoder::new(
            routecodex_v3_sse::SseTransportLimits::default(),
        ),
        transducer: V3OpenAiChatAnthropicSseTransducer::new(false),
        pending: VecDeque::new(),
        done_seen: false,
        finished: false,
        compatibility_profile,
        retain_response_cipher,
        provider_outcome,
    };
    Box::pin(futures_util::stream::unfold(state, move |mut s| {
        let request_id = request_id.clone();
        let session_id = session_id.clone();
        async move {
            loop {
                if let Some((frame, terminal)) = s.pending.pop_front() {
                    if terminal {
                        if let Err(error) = s
                            .provider_outcome
                            .response_control
                            .record_semantic_terminal(V3RuntimeSemanticTerminal::Success)
                        {
                            return Some((Err(error), s));
                        }
                    }
                    return Some((Ok(frame), s));
                }
                if s.finished {
                    return None;
                }
                let Some(chunk) = s.provider.next().await else {
                    s.finished = true;
                    let decoder_to_finish = std::mem::replace(
                        &mut s.decoder,
                        routecodex_v3_sse::SseIncrementalDecoder::new(
                            routecodex_v3_sse::SseTransportLimits::default(),
                        ),
                    );
                    let result = decoder_to_finish
                        .finish()
                        .map_err(|error| error.to_string())
                        .and_then(|_| s.transducer.finish());
                    if let Err(error) = result {
                        let recorded = s.provider_outcome.record_failure(&error).await;
                        return Some((
                            Err(recorded.map(|_| error).unwrap_or_else(|record| record)),
                            s,
                        ));
                    }
                    if !s.done_seen {
                        s.done_seen = true;
                        s.pending.push_back((
                            crate::hub_v1::FrameCommittedClientResponseJsonOperator::seal_done_sentinel(),
                            false,
                        ));
                    }
                    return s.pending.pop_front().map(|(frame, _)| (Ok(frame), s));
                };
                let result = match &chunk {
                    Err(error @ V3ProviderError::ClientDisconnect { .. }) => {
                        s.finished = true;
                        if let Err(observation_error) = s
                            .provider_outcome
                            .response_control
                            .record_client_disconnect()
                        {
                            return Some((Err(observation_error), s));
                        }
                        return Some((Err(error.to_string()), s));
                    }
                    Err(error) => Err(error.to_string()),
                    Ok(chunk) => s
                        .decoder
                        .push(routecodex_v3_sse::build_v3_sse_transport_in_01_raw_chunk(
                            chunk,
                        ))
                        .map_err(|error| error.to_string())
                        .and_then(|frames| {
                            for frame in frames {
                                let data = super::provider_sse_json_codec::collect_v3_provider_sse_json_data(
                                    frame.frame().fields(),
                                );
                                let data = data.trim();
                                if data.is_empty() {
                                    continue;
                                }
                                if data == "[DONE]" {
                                    s.transducer.finish()?;
                                    s.done_seen = true;
                                    s.pending.push_back((
                                        crate::hub_v1::FrameCommittedClientResponseJsonOperator::seal_done_sentinel(),
                                        false,
                                    ));
                                    continue;
                                }
                                if s.done_seen {
                                    return Err(
                                        "Anthropic SSE emitted data after [DONE]".to_string()
                                    );
                                }
                                let event: Value = serde_json::from_str(data)
                                    .map_err(|error| error.to_string())?;
                                let mut mark_terminal =
                                    event.get("type").and_then(Value::as_str) == Some("message_stop");
                                for payload in s.transducer.push_event(event)? {
                                    let governed = project_sse_event_payload(
                                        request_id.as_str(),
                                        Some(session_id.as_str()),
                                        payload,
                                        s.compatibility_profile.as_deref(),
                                        s.retain_response_cipher,
                                        s.provider_outcome.model_id.as_str(),
                                        &s.provider_outcome.response_control,
                                    )
                                    .map_err(|error| error.to_string())?;
                                    s.pending.push_back((
                                        FrameCommittedClientResponseJsonOperator::encode_sse_data(
                                            &governed,
                                        ),
                                        mark_terminal,
                                    ));
                                    mark_terminal = false;
                                }
                            }
                            Ok(())
                        }),
                };
                if let Err(error) = result {
                    s.finished = true;
                    let recorded = s.provider_outcome.record_failure(&error).await;
                    return Some((
                        Err(recorded.map(|_| error).unwrap_or_else(|record| record)),
                        s,
                    ));
                }
            }
        }
    }))
}

/// Gemini wire SSE -> native JSON -> governed OpenAI Chat JSON -> Chat SSE.
///
/// The full attempt stays buffered until materialization and projection finish.
/// The codec reports protocol facts only; Runtime commits provider success after
/// complete governance and sealing.
fn project_gemini_sse_as_openai_chat_stream(
    request_id: String,
    session_id: String,
    stream: routecodex_v3_provider_responses::V3ProviderSseStream,
    compatibility_profile: Option<String>,
    retain_response_cipher: bool,
    tool_thinking_enabled: bool,
    _stream_observation: V3RuntimeStreamObservation,
    _client_include_usage: bool,
    mut provider_outcome: super::relay_runtime_shared::V3RelaySseProviderOutcome,
) -> V3RelayProjectedSseStream {
    use futures_util::StreamExt;

    Box::pin(
        futures_util::stream::once(async move {
            let native = match crate::hub_v1::responses_relay_runtime::materialize_v3_provider_sse_as_canonical_response(
                V3HubProviderWireProtocol::Gemini,
                stream,
            )
            .await
            {
                Ok(native) => native,
                Err(error) => {
                    let reason = error.to_string();
                    let recorded = provider_outcome.record_failure(&reason).await;
                    return Err(recorded.map(|_| reason).unwrap_or_else(|record| record));
                }
            };

            let projected = match project_json_response(
                Some(&request_id),
                Some(&session_id),
                native,
                V3HubProviderWireProtocol::Gemini,
                &Value::Null,
                V3HubTransportIntent::Sse,
                &mut Vec::new(),
                compatibility_profile.as_deref(),
                retain_response_cipher,
                tool_thinking_enabled,
                &provider_outcome.model_id,
                true,
                &super::resp_chat_process_03_governed::V3HubRelaySerializedToolContext::default(),
                None,
            ) {
                Ok(projected) => projected,
                Err(error) => {
                    if let V3OpenAiChatRelayRuntimeError::Response(error) = &error {
                        provider_outcome.response_control.record_response_governance_failure(error.clone())?;
                    }
                    let reason = error.to_string();
                    let recorded = provider_outcome.record_failure(&reason).await;
                    return Err(recorded.map(|_| reason).unwrap_or_else(|record| record));
                }
            };

            let Value::Object(mut chat) = projected else {
                let reason = "projected OpenAI Chat response is not a JSON object".to_string();
                let recorded = provider_outcome.record_failure(&reason).await;
                return Err(recorded.map(|_| reason).unwrap_or_else(|record| record));
            };

            let choices = chat
                .get("choices")
                .and_then(Value::as_array)
                .cloned()
                .ok_or_else(|| "governed Chat response is missing choices".to_string())?;
            let usage = chat.remove("usage");
            chat.remove("choices");
            chat.insert(
                "object".to_string(),
                Value::String("chat.completion.chunk".to_string()),
            );

            let mut frames = Vec::<Vec<u8>>::new();
            let mut append_chunk = |chunk| {
                frames.push(FrameCommittedClientResponseJsonOperator::encode_sse_data(&Value::Object(chunk)));
            };

            for choice in choices.iter() {
                let choice_object = choice.as_object()
                    .ok_or_else(|| "governed Chat choice is not an object".to_string())?;

                if let Some(message) = choice_object.get("message").cloned() {
                    let mut delta = message;
                    if let Some(delta_object) = delta.as_object_mut() {
                        if let Some(tool_calls) = delta_object
                            .get_mut("tool_calls")
                            .and_then(Value::as_array_mut)
                        {
                            for (index, tool_call) in tool_calls.iter_mut().enumerate() {
                                if let Some(tool_call_object) = tool_call.as_object_mut() {
                                    tool_call_object.insert(
                                        "index".to_string(),
                                        Value::Number(index.into()),
                                    );
                                }
                            }
                        }
                    }

                    let mut chunk_choice = choice_object.clone();
                    chunk_choice.remove("message");
                    chunk_choice.remove("finish_reason");
                    chunk_choice.insert("delta".to_string(), delta);

                    let mut chunk = chat.clone();
                    chunk.insert(
                        "choices".to_string(),
                        Value::Array(vec![Value::Object(chunk_choice)]),
                    );
                    append_chunk(chunk);
                }

                if let Some(finish_reason) = choice_object.get("finish_reason").cloned() {
                    let mut terminal_choice = choice_object.clone();
                    terminal_choice.remove("message");
                    terminal_choice.insert("delta".to_string(), Value::Object(Default::default()));
                    terminal_choice.insert("finish_reason".to_string(), finish_reason);

                    let mut chunk = chat.clone();
                    chunk.insert(
                        "choices".to_string(),
                        Value::Array(vec![Value::Object(terminal_choice)]),
                    );
                    append_chunk(chunk);
                }
            }

            if let Some(usage) = usage {
                    let mut chunk = chat.clone();
                    chunk.insert("choices".to_string(), Value::Array(Vec::new()));
                    chunk.insert("usage".to_string(), usage);
                append_chunk(chunk);
            }

            frames.push(crate::hub_v1::FrameCommittedClientResponseJsonOperator::seal_done_sentinel());
            Ok(frames)
        })
        .flat_map(|result: Result<Vec<Vec<u8>>, String>| {
            let frames: Vec<Result<Vec<u8>, String>> = match result {
                Ok(frames) => frames.into_iter().map(Ok).collect(),
                Err(error) => vec![Err(error)],
            };
            futures_util::stream::iter(frames)
        }),
    )
}
