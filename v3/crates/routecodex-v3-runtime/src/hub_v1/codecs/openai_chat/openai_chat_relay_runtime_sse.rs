fn project_sse_event_payload(
    request_id: &str,
    session_id: Option<&str>,
    payload: Value,
    compatibility_profile: Option<&str>,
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

struct CrossProtocolChatSseUnfoldState {
    provider_protocol: V3HubProviderWireProtocol,
    provider: routecodex_v3_provider_responses::V3ProviderSseStream,
    decoder: routecodex_v3_sse::SseIncrementalDecoder,
    mainchain: routecodex_v3_protocol_ir::sse_trees::relay_sse::RelaySseMainchain,
    pending: VecDeque<(Vec<u8>, bool)>,
    done_seen: bool,
    finished: bool,
    stream_observation: V3RuntimeStreamObservation,
    compatibility_profile: Option<String>,
    provider_outcome: super::relay_runtime_shared::V3RelaySseProviderOutcome,
}

fn relay_ir_protocol(
    protocol: V3HubProviderWireProtocol,
) -> routecodex_v3_protocol_ir::types::ProtocolId {
    match protocol {
        V3HubProviderWireProtocol::Responses => routecodex_v3_protocol_ir::types::ProtocolId::Responses,
        V3HubProviderWireProtocol::Anthropic => routecodex_v3_protocol_ir::types::ProtocolId::Anthropic,
        V3HubProviderWireProtocol::Gemini => routecodex_v3_protocol_ir::types::ProtocolId::Gemini,
        _ => routecodex_v3_protocol_ir::types::ProtocolId::OpenaiChat,
    }
}

/// 跨协议 provider wire SSE -> protocol IR stream mainchain -> OpenAI Chat SSE。
///
/// 每个 provider 事件经 `ProtocolIrEngine::decode_stream_event` 归一化、由
/// `StreamAccumulator` 折叠，再经 `ProtocolIrEngine::encode_stream_event`
/// 投影为 Chat wire 事件（主链在 `routecodex-v3-protocol-ir::relay_sse`）；
/// Runtime 只保留 SSE framing、观察上报与客户端治理调度。
fn project_cross_protocol_sse_as_openai_chat_stream(
    request_id: String,
    session_id: String,
    provider_wire_protocol: V3HubProviderWireProtocol,
    stream: routecodex_v3_provider_responses::V3ProviderSseStream,
    compatibility_profile: Option<String>,
    stream_observation: V3RuntimeStreamObservation,
    client_include_usage: bool,
    provider_outcome: super::relay_runtime_shared::V3RelaySseProviderOutcome,
) -> V3RelayProjectedSseStream {
    use futures_util::StreamExt;
    let ir_protocol = relay_ir_protocol(provider_wire_protocol);
    let honor_client_usage = provider_wire_protocol == V3HubProviderWireProtocol::Responses;
    let mainchain = routecodex_v3_protocol_ir::sse_trees::relay_sse::RelaySseMainchain::new(
        ir_protocol,
        routecodex_v3_protocol_ir::types::ProtocolId::OpenaiChat,
    )
    .with_client_include_usage(if honor_client_usage {
        client_include_usage
    } else {
        true
    });
    let state = CrossProtocolChatSseUnfoldState {
        provider_protocol: provider_wire_protocol,
        provider: stream,
        decoder: routecodex_v3_sse::SseIncrementalDecoder::new(
            routecodex_v3_sse::SseTransportLimits::default(),
        ),
        mainchain,
        pending: VecDeque::new(),
        done_seen: false,
        finished: false,
        stream_observation,
        compatibility_profile,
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
                        .and_then(|_| s.mainchain.finish().map_err(|error| error.to_string()))
                        .and_then(|payloads| {
                            for payload in payloads {
                                let governed = project_sse_event_payload(
                                    request_id.as_str(),
                                    Some(session_id.as_str()),
                                    payload,
                                    s.compatibility_profile.as_deref(),
                                    s.provider_outcome.model_id.as_str(),
                                    &s.provider_outcome.response_control,
                                )
                                .map_err(|error| error.to_string())?;
                                s.pending.push_back((
                                    FrameCommittedClientResponseJsonOperator::encode_sse_data(
                                        &governed,
                                    ),
                                    false,
                                ));
                            }
                            Ok(())
                        });
                    if let Err(error) = result {
                        let recorded = s.provider_outcome.record_failure(&error).await;
                        return Some((
                            Err(recorded.map(|_| error).unwrap_or_else(|record| record)),
                            s,
                        ));
                    }
                    if !s.done_seen
                        && matches!(
                            s.provider_protocol,
                            V3HubProviderWireProtocol::Anthropic | V3HubProviderWireProtocol::Gemini
                        )
                    {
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
                                let data = super::provider_sse_json_codec::collect_v3_provider_sse_json_data_cow(
                                    frame.frame().fields(),
                                );
                                let data = data.trim();
                                if data.is_empty() {
                                    if matches!(
                                        s.provider_protocol,
                                        V3HubProviderWireProtocol::Responses
                                    ) && s.done_seen
                                        && frame.frame().fields().iter().any(|field| {
                                            matches!(
                                                field,
                                                routecodex_v3_sse::SseField::Named { name, .. }
                                                    if name == "event"
                                            )
                                        })
                                    {
                                        return Err(
                                            "Responses SSE emitted an event without data after response.completed"
                                                .to_string(),
                                        );
                                    }
                                    continue;
                                }
                                if data == "[DONE]" {
                                    if matches!(
                                        s.provider_protocol,
                                        V3HubProviderWireProtocol::Anthropic
                                    ) {
                                        let payloads =
                                            s.mainchain.finish().map_err(|error| error.to_string())?;
                                        for payload in payloads {
                                            let governed = project_sse_event_payload(
                                                request_id.as_str(),
                                                Some(session_id.as_str()),
                                                payload,
                                                s.compatibility_profile.as_deref(),
                                                s.provider_outcome.model_id.as_str(),
                                                &s.provider_outcome.response_control,
                                            )
                                            .map_err(|error| error.to_string())?;
                                            s.pending.push_back((
                                                FrameCommittedClientResponseJsonOperator::encode_sse_data(&governed),
                                                false,
                                            ));
                                        }
                                        s.done_seen = true;
                                        s.pending.push_back((
                                            crate::hub_v1::FrameCommittedClientResponseJsonOperator::seal_done_sentinel(),
                                            false,
                                        ));
                                    }
                                    continue;
                                }
                                if crate::hub_v1::is_v3_provider_sse_transport_keepalive_data(
                                    &data,
                                ) {
                                    continue;
                                }
                                if s.done_seen {
                                    if matches!(
                                        s.provider_protocol,
                                        V3HubProviderWireProtocol::Responses
                                    ) && is_v3_responses_settlement_tail_frame(&data)
                                    {
                                        continue;
                                    }
                                    let preview: String = data.chars().take(300).collect();
                                    return Err(format!(
                                        "{:?} SSE emitted data after terminal: {preview}",
                                        s.provider_protocol
                                    ));
                                }
                                let mut event: Value =
                                    serde_json::from_str(&data).map_err(|error| error.to_string())?;
                                if !event.is_object() {
                                    continue;
                                }
                                if matches!(
                                    s.provider_protocol,
                                    V3HubProviderWireProtocol::Responses
                                ) {
                                    crate::hub_v1::normalize_v3_responses_function_call_arguments(
                                        &mut event,
                                    )?;
                                    s.stream_observation
                                        .record_provider_event_json(&event)
                                        .map_err(|error| error.to_string())?;
                                }
                                let event_type = event
                                    .get("type")
                                    .and_then(Value::as_str)
                                    .unwrap_or_default()
                                    .to_string();
                                let terminal_event = match s.provider_protocol {
                                    V3HubProviderWireProtocol::Responses => {
                                        event_type == "response.completed"
                                            || event_type == "response.incomplete"
                                    }
                                    V3HubProviderWireProtocol::Anthropic => {
                                        event_type == "message_stop"
                                    }
                                    V3HubProviderWireProtocol::Gemini => event
                                        .get("candidates")
                                        .and_then(Value::as_array)
                                        .is_some_and(|candidates| {
                                            candidates.iter().any(|candidate| {
                                                candidate.get("finishReason").is_some()
                                            })
                                        }),
                                    _ => false,
                                };
                                let mut mark_terminal = matches!(
                                    s.provider_protocol,
                                    V3HubProviderWireProtocol::Anthropic
                                ) && terminal_event;
                                for payload in s
                                    .mainchain
                                    .push_provider_event(&event)
                                    .map_err(|error| error.to_string())?
                                {
                                    let governed = project_sse_event_payload(
                                        request_id.as_str(),
                                        Some(session_id.as_str()),
                                        payload,
                                        s.compatibility_profile.as_deref(),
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
                                if terminal_event
                                    && matches!(
                                        s.provider_protocol,
                                        V3HubProviderWireProtocol::Responses
                                    )
                                {
                                    s.done_seen = true;
                                    s.pending.push_back((
                                        crate::hub_v1::FrameCommittedClientResponseJsonOperator::seal_done_sentinel(),
                                        false,
                                    ));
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