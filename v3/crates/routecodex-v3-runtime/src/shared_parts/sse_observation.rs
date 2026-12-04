use crate::execution_control::V3SharedProviderAttemptSseStream as V3ProviderAttemptSseStream;
use crate::hub_v1::{
    classify_v3_provider_sse_json_data, collect_v3_provider_sse_json_data,
    is_v3_provider_sse_keepalive_text, normalize_v3_provider_sse_json_data_for_event_name,
    parse_v3_provider_sse_json_data, V3ProviderResponsesJsonFrameOutcome,
    V3RuntimeStreamObservation,
};
use crate::shared_custom_tool_function_sse::{
    apply_custom_tool_function_sse_chunk_buffered, flush_custom_tool_function_sse_buffer,
};
use futures_util::{stream, StreamExt};
use routecodex_v3_error::{
    V3ErrorSourceKind, V3ExternalErrorKind, V3ExternalErrorLink, V3InternalErrorCode,
};
#[cfg(test)]
use routecodex_v3_provider_responses::V3ProviderResp14Raw;
use routecodex_v3_provider_responses::{V3ProviderError, V3ProviderSseStream};
use routecodex_v3_sse::{
    build_v3_sse_transport_in_01_raw_chunk, SseField, SseIncrementalDecoder, SseTransportError,
    SseTransportLimits,
};

#[cfg(test)]
use super::protocol_helpers::{
    project_provider_raw_to_client_payload_inner, V3ProviderResponseProjection,
};
#[cfg(test)]
use super::stream_idle_budget::v3_direct_sse_default_timeout;
use super::stream_idle_budget::{
    direct_external_error, direct_internal_error, direct_plain_error, V3DirectSourceError,
    V3DirectSourceResult,
};

pub(crate) fn build_v3_provider_sse_json_error(
    provider_id: &str,
    code: &str,
    message: String,
) -> V3DirectSourceError {
    direct_external_error(
        V3ErrorSourceKind::ProviderFailure,
        "V3ProviderResp14Raw",
        code,
        message.clone(),
        V3ExternalErrorLink {
            kind: V3ExternalErrorKind::Provider,
            status: None,
            code: Some(code.to_string()),
            provider_id: Some(provider_id.to_string()),
            upstream_request_id: None,
            message: Some(message),
        },
    )
}

#[cfg(test)]
pub(crate) fn observed_sse_client_stream(
    provider_id: String,
    stream: V3ProviderSseStream,
    usage_observation: V3RuntimeStreamObservation,
    compatibility_profile: Option<&str>,
    provider_protocol: crate::hub_v1::V3HubProviderWireProtocol,
) -> V3ProviderAttemptSseStream {
    observed_sse_client_stream_with_protocol(
        provider_id,
        stream,
        usage_observation,
        v3_direct_sse_default_timeout(),
        compatibility_profile,
        None,
        provider_protocol,
        None,
    )
}

#[cfg(test)]
pub(crate) fn observed_sse_client_stream_with_timeout(
    provider_id: String,
    stream: V3ProviderSseStream,
    usage_observation: V3RuntimeStreamObservation,
    frame_interval_timeout: std::time::Duration,
    compatibility_profile: Option<&str>,
) -> V3ProviderAttemptSseStream {
    observed_sse_client_stream_with_timeout_and_request_id(
        provider_id,
        String::new(),
        stream,
        usage_observation,
        frame_interval_timeout,
        compatibility_profile,
        None,
        crate::hub_v1::V3HubProviderWireProtocol::Responses,
    )
}

pub(crate) fn observed_sse_client_stream_with_timeout_and_request_id(
    provider_id: String,
    request_id: String,
    stream: V3ProviderSseStream,
    usage_observation: V3RuntimeStreamObservation,
    frame_interval_timeout: std::time::Duration,
    compatibility_profile: Option<&str>,
    custom_tool_function_binding: Option<provider_compat_core::CustomToolFunctionBinding>,
    provider_protocol: crate::hub_v1::V3HubProviderWireProtocol,
) -> V3ProviderAttemptSseStream {
    observed_sse_client_stream_with_protocol(
        provider_id,
        stream,
        usage_observation,
        frame_interval_timeout,
        compatibility_profile,
        custom_tool_function_binding,
        provider_protocol,
        Some(request_id),
    )
}

pub(crate) fn observed_sse_client_stream_with_protocol(
    provider_id: String,
    stream: V3ProviderSseStream,
    usage_observation: V3RuntimeStreamObservation,
    frame_interval_timeout: std::time::Duration,
    compatibility_profile: Option<&str>,
    custom_tool_function_binding: Option<provider_compat_core::CustomToolFunctionBinding>,
    provider_protocol: crate::hub_v1::V3HubProviderWireProtocol,
    _request_id: Option<String>,
) -> V3ProviderAttemptSseStream {
    struct ObservedState {
        stream: V3ProviderSseStream,
        decoder: SseIncrementalDecoder,
        usage_observation: V3RuntimeStreamObservation,
        provider_id: String,
        done: bool,
        terminal_observed: bool,
        semantic_deadline: tokio::time::Instant,
        compatibility_profile: Option<String>,
        compatibility_buffer: Vec<u8>,
        custom_tool_function_sse_state: provider_compat_core::CustomToolFunctionSseState,
    }

    V3ProviderAttemptSseStream::new(Box::pin(stream::unfold(
        ObservedState {
            stream,
            decoder: SseIncrementalDecoder::new(SseTransportLimits::default()),
            usage_observation,
            provider_id,
            done: false,
            terminal_observed: false,
            semantic_deadline: tokio::time::Instant::now() + frame_interval_timeout,
            compatibility_profile: compatibility_profile.map(ToOwned::to_owned),
            compatibility_buffer: Vec::new(),
            custom_tool_function_sse_state: provider_compat_core::CustomToolFunctionSseState::new(
                custom_tool_function_binding.unwrap_or_default(),
            ),
        },
        move |mut state| async move {
            if state.done {
                return None;
            }
            let next = match tokio::time::timeout_at(state.semantic_deadline, state.stream.next())
                .await
            {
                Ok(next) => next,
                Err(_) if state.terminal_observed => {
                    return None;
                }
                Err(_) => {
                    state.done = true;
                    let error = direct_external_error(
                        V3ErrorSourceKind::ProviderFailure,
                        "V3ProviderResp14Raw",
                        "provider_response_sse_inter_event_timeout",
                        "provider response SSE stream did not produce the next frame within timeout",
                        V3ExternalErrorLink {
                            kind: V3ExternalErrorKind::Provider,
                            status: None,
                            code: Some("PROVIDER_RESPONSE_SSE_INTER_EVENT_TIMEOUT".to_string()),
                            provider_id: Some(state.provider_id.clone()),
                            upstream_request_id: None,
                            message: Some(
                                "provider response SSE stream did not produce the next frame within timeout"
                                    .to_string(),
                            ),
                        },
                    );
                    return Some((Err(error), state));
                }
            };
            match next {
                Some(Ok(chunk)) => {
                    let custom_tool_function_profile = state.compatibility_profile.as_deref()
                        == Some(provider_compat_core::CUSTOM_TOOL_FUNCTION_PROFILE);
                    let client_chunk = if state.compatibility_profile.as_deref()
                        == Some("responses:deepseek-console-go")
                    {
                        apply_deepseek_console_go_sse_chunk_buffered(
                            &mut state.compatibility_buffer,
                            &chunk,
                        )
                        .into()
                    } else if custom_tool_function_profile {
                        apply_custom_tool_function_sse_chunk_buffered(
                            &mut state.compatibility_buffer,
                            &mut state.custom_tool_function_sse_state,
                            &chunk,
                        )
                        .into()
                    } else if state
                        .compatibility_profile
                        .as_deref()
                        .is_some_and(is_cc_sol_thinking_tags_profile)
                    {
                        apply_cc_sol_thinking_tags_to_sse_chunk_buffered(
                            &mut state.compatibility_buffer,
                            &chunk,
                        )
                        .into()
                    } else {
                        chunk.clone()
                    };
                    let result = observe_sse_frame_chunk(
                        &state.provider_id,
                        &chunk,
                        &mut state.decoder,
                        &state.usage_observation,
                        provider_protocol,
                    );
                    let result = match result {
                        Ok((terminal, semantic)) => {
                            state.terminal_observed |= terminal;
                            if terminal {
                                state.semantic_deadline =
                                    tokio::time::Instant::now() + frame_interval_timeout;
                            }
                            if semantic && !terminal {
                                state.semantic_deadline =
                                    tokio::time::Instant::now() + frame_interval_timeout;
                            }
                            Ok(chunk)
                        }
                        Err(error) => Err(error),
                    };
                    if result.is_err() {
                        state.done = true;
                    }
                    Some((result.map(|_| client_chunk), state))
                }
                Some(Err(error)) => {
                    state.done = true;
                    Some((Err(provider_body_source(error)), state))
                }
                None => {
                    let custom_tool_function_profile = state.compatibility_profile.as_deref()
                        == Some(provider_compat_core::CUSTOM_TOOL_FUNCTION_PROFILE);
                    let buffered_client_chunk = if state
                        .compatibility_profile
                        .as_deref()
                        .is_some_and(is_cc_sol_thinking_tags_profile)
                    {
                        let buffered = std::mem::take(&mut state.compatibility_buffer);
                        if buffered.is_empty() {
                            None
                        } else {
                            Some(apply_cc_sol_thinking_tags_to_sse_chunk(&buffered))
                        }
                    } else if custom_tool_function_profile {
                        flush_custom_tool_function_sse_buffer(
                            &mut state.compatibility_buffer,
                            &mut state.custom_tool_function_sse_state,
                            !state.decoder.remaining_bytes().is_empty(),
                        )
                    } else {
                        None
                    };
                    if let Some(client_chunk) = buffered_client_chunk {
                        state.done = true;
                        return Some((Ok(client_chunk.into()), state));
                    }
                    let decoder = std::mem::replace(
                        &mut state.decoder,
                        SseIncrementalDecoder::new(SseTransportLimits::default()),
                    );
                    match decoder
                        .finish()
                        .map_err(|error| sse_transport_source(&state.provider_id, error))
                    {
                        Ok(()) if state.terminal_observed => None,
                        Ok(()) => {
                            state.done = true;
                            Some((
                                Err(direct_external_error(
                                    V3ErrorSourceKind::ProviderFailure,
                                    "V3ProviderResp14Raw",
                                    "provider_response_sse_stream",
                                    "provider response SSE stream ended without a terminal semantic event",
                                    V3ExternalErrorLink {
                                        kind: V3ExternalErrorKind::Provider,
                                        status: None,
                                        code: Some(
                                            "PROVIDER_RESPONSE_SSE_MISSING_TERMINAL".to_string(),
                                        ),
                                        provider_id: Some(state.provider_id.clone()),
                                        upstream_request_id: None,
                                        message: Some(
                                            "provider response SSE stream ended without a terminal semantic event"
                                                .to_string(),
                                        ),
                                    },
                                )),
                                state,
                            ))
                        }
                        Err(error) => {
                            state.done = true;
                            Some((Err(error), state))
                        }
                    }
                }
            }
        },
    )))
}

pub(crate) fn apply_cc_sol_thinking_tags_to_sse_chunk(chunk: &[u8]) -> Vec<u8> {
    let Ok(text) = std::str::from_utf8(chunk) else {
        return chunk.to_vec();
    };
    let mut output = String::with_capacity(text.len());
    for line in text.split_inclusive('\n') {
        let Some(data) = line.strip_prefix("data:") else {
            output.push_str(line);
            continue;
        };
        let data = data.strip_prefix(' ').unwrap_or(data);
        let data = data.trim_end_matches(['\r', '\n']);
        let Ok(payload) = serde_json::from_str::<serde_json::Value>(data) else {
            output.push_str(line);
            continue;
        };
        let payload = provider_compat_core::apply_cc_sol_response_compat(payload);
        let encoded = match serde_json::to_string(&payload) {
            Ok(encoded) => encoded,
            Err(_) => {
                output.push_str(line);
                continue;
            }
        };
        output.push_str("data:");
        if line.strip_prefix("data: ").is_some() {
            output.push(' ');
        }
        output.push_str(&encoded);
        if line.ends_with('\n') {
            output.push('\n');
        }
    }
    output.into_bytes()
}

pub(crate) fn apply_cc_sol_thinking_tags_to_sse_chunk_buffered(
    buffer: &mut Vec<u8>,
    chunk: &[u8],
) -> Vec<u8> {
    buffer.extend_from_slice(chunk);
    let mut output = Vec::new();
    while let Some(end) = buffer.windows(2).position(|window| window == b"\n\n") {
        let frame_end = end + 2;
        let frame: Vec<u8> = buffer.drain(..frame_end).collect();
        output.extend(apply_cc_sol_thinking_tags_to_sse_chunk(&frame));
    }
    output
}

pub(crate) fn is_cc_sol_thinking_tags_profile(profile: &str) -> bool {
    matches!(profile.trim(), "responses:thinking-tags" | "responses:cc")
}

pub(crate) fn apply_deepseek_console_go_sse_chunk_buffered(
    buffer: &mut Vec<u8>,
    chunk: &[u8],
) -> Vec<u8> {
    buffer.extend_from_slice(chunk);
    let mut output = Vec::new();
    while let Some(end) = buffer.windows(2).position(|window| window == b"\n\n") {
        let frame_end = end + 2;
        let frame: Vec<u8> = buffer.drain(..frame_end).collect();
        output.extend(apply_deepseek_console_go_sse_chunk(&frame));
    }
    output
}

pub(crate) fn apply_deepseek_console_go_sse_chunk(frame: &[u8]) -> Vec<u8> {
    let text = String::from_utf8_lossy(frame);
    let mut output = String::new();
    for line in text.split_inclusive('\n') {
        let Some(data) = line.strip_prefix("data:") else {
            output.push_str(line);
            continue;
        };
        let newline = data.ends_with('\n');
        let value = data.trim().trim_end_matches('\n');
        let Ok(mut payload) = serde_json::from_str::<serde_json::Value>(value) else {
            output.push_str(line);
            continue;
        };
        let Some(item) = payload.get("item").cloned() else {
            output.push_str(line);
            continue;
        };
        let compatible = provider_compat_core::apply_deepseek_console_go_response_compat(
            serde_json::json!({"output": [item]}),
        );
        let Some(item) = compatible.get("output").and_then(|items| items.get(0)) else {
            output.push_str(line);
            continue;
        };
        if let Some(object) = payload.as_object_mut() {
            object.insert("item".to_string(), item.clone());
        }
        output.push_str("data:");
        output.push_str(&serde_json::to_string(&payload).unwrap_or_else(|_| value.to_string()));
        if newline {
            output.push('\n');
        }
    }
    output.into_bytes()
}

pub(crate) fn observe_sse_frame_chunk(
    provider_id: &str,
    chunk: &[u8],
    decoder: &mut SseIncrementalDecoder,
    usage_observation: &V3RuntimeStreamObservation,
    provider_protocol: crate::hub_v1::V3HubProviderWireProtocol,
) -> V3DirectSourceResult<(bool, bool)> {
    let frames = decoder
        .push(build_v3_sse_transport_in_01_raw_chunk(chunk))
        .map_err(|error| sse_transport_source(provider_id, error))?;
    let mut terminal_observed = false;
    let mut semantic_observed = false;
    for frame in frames {
        let fields = frame.frame().fields();
        observe_sse_usage_frame(provider_id, fields, usage_observation)?;
        let data = normalize_v3_provider_sse_json_data_for_event_name(provider_protocol, fields)
            .map_err(|message| {
                direct_plain_error(
                    V3ErrorSourceKind::ProviderFailure,
                    "V3ProviderResp14Raw",
                    "provider_response_sse_event_invalid",
                    message,
                )
            })?;
        let classification =
            classify_v3_provider_sse_json_data(provider_protocol, &data).map_err(|message| {
                direct_plain_error(
                    V3ErrorSourceKind::ProviderFailure,
                    "V3ProviderResp14Raw",
                    "provider_response_sse_event_invalid",
                    message,
                )
            })?;
        if let Some(V3ProviderResponsesJsonFrameOutcome::Failure { code, message }) =
            classification.as_ref()
        {
            return Err(direct_plain_error(
                V3ErrorSourceKind::ProviderFailure,
                "V3ProviderResp14Raw",
                code.clone(),
                message.clone(),
            ));
        }
        semantic_observed |= classification.is_some();
        terminal_observed |= matches!(
            classification,
            Some(
                V3ProviderResponsesJsonFrameOutcome::Terminal
                    | V3ProviderResponsesJsonFrameOutcome::TerminalWithoutOutput,
            )
        );
    }
    Ok((terminal_observed, semantic_observed))
}

/// 从 provider SSE 事件帧提取归一化后的 usage（input/output/cache tokens），
/// 写入流观测器供 server 端 console 打印。SSE 在此处逐帧解码为 JSON
/// （inbound 归一化边界），提取只消费解码后的 JSON 事件，不触碰传输层语义。
pub(crate) fn observe_sse_usage_frame(
    provider_id: &str,
    fields: &[SseField],
    usage_observation: &V3RuntimeStreamObservation,
) -> V3DirectSourceResult<()> {
    let data = collect_v3_provider_sse_json_data(fields);
    // keepalive 文本帧不是 JSON 载荷：usage 观测直接放行，不把它打成
    // provider SSE event invalid（分类边界已在 classify 内统一忽略）。
    if is_v3_provider_sse_keepalive_text(&data) {
        return Ok(());
    }
    let Some(event) = parse_v3_provider_sse_json_data(&data).map_err(|error| {
        direct_external_error(
            V3ErrorSourceKind::ProviderFailure,
            "V3ProviderResp14Raw",
            "provider_response_sse_event_invalid",
            error.clone(),
            V3ExternalErrorLink {
                kind: V3ExternalErrorKind::Provider,
                status: None,
                code: Some("PROVIDER_RESPONSE_SSE_EVENT_INVALID".to_string()),
                provider_id: Some(provider_id.to_string()),
                upstream_request_id: None,
                message: Some(error),
            },
        )
    })?
    else {
        return Ok(());
    };
    usage_observation
        .record_provider_event_json(&event)
        .map_err(|error| {
            direct_plain_error(
                V3ErrorSourceKind::RuntimeFailure,
                "V3ProviderResp14Raw",
                "provider_response_sse_usage_observation_failed",
                error,
            )
        })
}

pub(crate) fn provider_body_source(error: V3ProviderError) -> V3DirectSourceError {
    let message = error.to_string();
    match error {
        V3ProviderError::ClientDisconnect { provider_id, .. } => direct_plain_error(
            V3ErrorSourceKind::ClientDisconnect,
            "V3ProviderResp14Raw",
            "client_disconnect",
            format!("client disconnected while reading provider {provider_id} response"),
        ),
        V3ProviderError::ResponseBody {
            provider_id,
            reason,
            ..
        } => direct_external_error(
            V3ErrorSourceKind::ProviderFailure,
            "V3ProviderResp14Raw",
            "provider_response_body_error",
            message,
            V3ExternalErrorLink {
                kind: V3ExternalErrorKind::Provider,
                status: None,
                code: Some("PROVIDER_RESPONSE_BODY".to_string()),
                provider_id: Some(provider_id.clone()),
                upstream_request_id: None,
                message: Some(reason.clone()),
            },
        ),
        V3ProviderError::MalformedSse {
            provider_id,
            reason,
            ..
        } => direct_external_error(
            V3ErrorSourceKind::ProviderFailure,
            "V3ProviderResp14Raw",
            "provider_malformed_sse",
            message,
            V3ExternalErrorLink {
                kind: V3ExternalErrorKind::Provider,
                status: None,
                code: Some("PROVIDER_MALFORMED_SSE".to_string()),
                provider_id: Some(provider_id.clone()),
                upstream_request_id: None,
                message: Some(reason.clone()),
            },
        ),
        V3ProviderError::InternalTransport { lane, .. } => {
            let stage = match lane {
                routecodex_v3_provider_responses::V3ProviderInternalTransportLane::Request => {
                    "V3Transport13ResponsesHttpRequest"
                }
                routecodex_v3_provider_responses::V3ProviderInternalTransportLane::Response => {
                    "V3ProviderResp14Raw"
                }
            };
            direct_internal_error(
                V3ErrorSourceKind::RuntimeFailure,
                stage,
                "provider_internal_transport_error",
                message,
                if stage == "V3Transport13ResponsesHttpRequest" {
                    V3InternalErrorCode::V3Transport13ResponsesHttpRequest
                } else {
                    V3InternalErrorCode::V3ProviderResp14Raw
                },
            )
        }
        _ => direct_plain_error(
            V3ErrorSourceKind::ProviderFailure,
            "V3ProviderResp14Raw",
            "provider_response_body_error",
            message,
        ),
    }
}

pub(crate) fn sse_transport_source(
    provider_id: &str,
    error: SseTransportError,
) -> V3DirectSourceError {
    direct_external_error(
        V3ErrorSourceKind::ProviderFailure,
        "V3ProviderResp14Raw",
        "provider_response_sse_invalid",
        error.to_string(),
        V3ExternalErrorLink {
            kind: V3ExternalErrorKind::Provider,
            status: None,
            code: Some("PROVIDER_RESPONSE_SSE_INVALID".to_string()),
            provider_id: Some(provider_id.to_string()),
            upstream_request_id: None,
            message: Some(error.to_string()),
        },
    )
}

#[cfg(test)]
pub(crate) async fn project_provider_raw_to_client_payload(
    raw: V3ProviderResp14Raw,
) -> V3DirectSourceResult<V3ProviderResponseProjection> {
    let profile = raw.compatibility_profile();
    let capabilities = if profile.is_some_and(|value| {
        is_cc_sol_thinking_tags_profile(value) || value == "responses:deepseek-console-go"
    }) {
        ["reasoning"].as_slice()
    } else {
        ["text"].as_slice()
    };
    let plan = crate::direct_response_hooks::compile_direct_response_compat_plan(
        crate::direct_response_hooks::V3DirectResponseCompatFacts {
            provider_protocol: crate::hub_v1::V3HubProviderWireProtocol::Responses,
            canonical_model_id: "test-model",
            model_capabilities: capabilities,
            compatibility_profile: profile,
        },
    )
    .expect("test raw compatibility profile must compile");
    project_provider_raw_to_client_payload_inner(raw, &plan, false, false, false).await
}
