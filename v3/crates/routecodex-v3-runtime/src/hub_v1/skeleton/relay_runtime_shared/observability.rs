//! relay observability、SSE 响应链 trace 与客户端 SSE usage 观测。

use crate::hub_v1::{V3HubEntryProtocol, V3RuntimeObservability, V3RuntimeStreamObservation};
use routecodex_v3_error::{V3Error06ClientProjected, V3_ERROR_CHAIN_NODE_IDS};
use routecodex_v3_sse::{
    build_v3_sse_transport_in_01_raw_chunk, SseIncrementalDecoder, SseTransportLimits,
};
use routecodex_v3_target::V3Target10ConcreteProviderSelected;
use futures_util::StreamExt;
use std::pin::Pin;

/// SSE 响应链 trace 节点（共享版；替代各 runtime 的本地副本）。
pub fn push_sse_response_chain_trace(trace: &mut Vec<&'static str>) {
    trace.extend([
        "V3ProviderRespInbound01Raw",
        "ProviderRespCompat02ProviderCompat",
        "V3HubRespInbound02Normalized",
        "V3HubRespChatProcess03Governed",
        "V3HubRespOutbound05ClientSemantic",
        "V3ServerRespOutbound06ClientFrame",
    ]);
}

/// Error06 投影输出（共享版；返回 (projected, trace)，runtime 组装自身 Output）。
pub fn error_output(
    source: routecodex_v3_error::V3Error01SourceRaised,
    status: u16,
    provider_id: &str,
    mut trace: Vec<&'static str>,
) -> (
    Result<
        V3Error06ClientProjected,
        crate::provider_failure_runtime_policy::V3RelayErrorOperatorFault,
    >,
    Vec<&'static str>,
) {
    let projected = crate::provider_failure_runtime_policy::project_v3_relay_error_source(
        source,
        routecodex_v3_error::V3ErrorActionScope::ProviderInstance {
            provider_id: provider_id.to_string(),
        },
        0,
        Some(status),
    );
    if projected.is_ok() {
        trace.extend(V3_ERROR_CHAIN_NODE_IDS);
    }
    (projected, trace)
}

/// 唯一共享 relay observability 构建器：Responses / OpenAI Chat / Anthropic /
/// Gemini 四个 relay runtime 统一从这里构造 `V3RuntimeObservability`，禁止各
/// runtime 各自复制字段映射。只写入 typed observability 侧信道，绝不进入业务
/// payload；Server 负责人类可读 console 投影。
pub(crate) fn build_v3_relay_observability(
    entry_protocol: &str,
    selected: &V3Target10ConcreteProviderSelected,
    transport: &str,
) -> V3RuntimeObservability {
    V3RuntimeObservability {
        entry_protocol: entry_protocol.to_string(),
        execution_mode: "relay".to_string(),
        transport: transport.to_string(),
        routing_group_id: Some(selected.route.routing_group_id.clone()),
        route_classification_reason: Some(selected.route.route_classification_reason.clone()),
        pool_id: Some(selected.route.pool_id.clone()),
        provider_id: Some(selected.candidate.provider_id.clone()),
        auth_alias: Some(selected.candidate.auth_alias.clone()),
        provider_key: Some(format!(
            "{}:{}:{}:{}",
            selected.candidate.provider_id,
            selected.candidate.interface_id,
            selected.candidate.auth_alias,
            selected.candidate.model_id
        )),
        provider_type: Some(selected.candidate.provider_type.clone()),
        model_id: Some(selected.candidate.model_id.clone()),
        wire_model: Some(selected.candidate.wire_model.clone()),
        provider_status: None,
        response_status: None,
        finish_reason: None,
        attempts: Some(selected.attempts),
        unavailable_candidates: selected.unavailable_candidates.clone(),
        provider_failure_events: Vec::new(),
        target_path: selected.candidate.path.clone(),
        usage: None,
        timing: None,
    }
}

/// Chat / Gemini relay 客户端 SSE 流类型。
pub(crate) type V3RelayClientSseStream =
    Pin<Box<dyn futures_util::Stream<Item = Result<Vec<u8>, String>> + Send>>;
pub(crate) type V3RelayProjectedSseStream = V3RelayClientSseStream;
/// A provider attempt may cross the Broker -> Front boundary only after its
/// complete projected stream has been validated.  The committed stream is
/// therefore infallible: provider failures remain in Error01 -> Error05 and
/// cannot be observed as a client SSE item or EOF.
pub(crate) type V3RelayCommittedSseStream = crate::nodes::V3CommittedClientSseStream;

/// 客户端 SSE usage 观测包装：逐帧解码客户端协议 wire（openai_chat chunk /
/// gemini chunk），把 usage / finish_reason 写入 typed stream observation；
/// chat/gemini wire 无 `status` 字段，语义 finish_reason 出现即推导
/// `completed` 终态。只观测，不改写任何业务字节。输入允许任意满足同一
/// 字节流契约的流类型（codec 投影后的关联类型），内部统一装箱为共享
/// `V3RelayClientSseStream`。
pub(crate) fn wrap_v3_relay_client_sse_usage_observation<S>(
    stream: S,
    protocol: V3HubEntryProtocol,
    observation: V3RuntimeStreamObservation,
) -> V3RelayClientSseStream
where
    S: futures_util::Stream<Item = Result<Vec<u8>, String>> + Send + 'static,
{
    struct StreamState {
        stream: V3RelayClientSseStream,
        decoder: SseIncrementalDecoder,
        observation: V3RuntimeStreamObservation,
        done: bool,
    }

    Box::pin(futures_util::stream::unfold(
        StreamState {
            stream: Box::pin(stream),
            decoder: SseIncrementalDecoder::new(SseTransportLimits::default()),
            observation,
            done: false,
        },
        move |mut state| async move {
            if state.done {
                return None;
            }
            match state.stream.next().await {
                Some(Ok(chunk)) => {
                    let result = observe_relay_client_sse_usage_chunk(
                        &chunk,
                        protocol,
                        &mut state.decoder,
                        &state.observation,
                    );
                    match result {
                        Ok(()) => Some((Ok(chunk), state)),
                        Err(error) => {
                            state.done = true;
                            Some((Err(error), state))
                        }
                    }
                }
                Some(Err(error)) => {
                    state.done = true;
                    Some((Err(error), state))
                }
                None => {
                    state.done = true;
                    let decoder = std::mem::replace(
                        &mut state.decoder,
                        SseIncrementalDecoder::new(SseTransportLimits::default()),
                    );
                    match decoder.finish() {
                        Ok(()) => None,
                        Err(error) => Some((Err(error.to_string()), state)),
                    }
                }
            }
        },
    ))
}

pub(crate) fn observe_relay_client_sse_usage_chunk(
    chunk: &[u8],
    protocol: V3HubEntryProtocol,
    decoder: &mut SseIncrementalDecoder,
    observation: &V3RuntimeStreamObservation,
) -> Result<(), String> {
    let frames = decoder
        .push(build_v3_sse_transport_in_01_raw_chunk(chunk))
        .map_err(|error| error.to_string())?;
    for frame in frames {
        let object = crate::sse_object_pipeline::SseObjectFrame::from_frame(&frame);
        if object.is_done() || !object.has_data() {
            continue;
        }
        if !object.is_json_valid() {
            return Err("relay client SSE data is not valid JSON".to_owned());
        }
        let Some(event) = object.data_value() else {
            continue;
        };
        if !event.is_object() {
            continue;
        }
        match protocol {
            V3HubEntryProtocol::Responses => {
                let mut normalized = event.clone();
                crate::hub_v1::normalize_v3_responses_function_call_arguments(&mut normalized)?;
                let semantic = crate::hub_v1::classify_v3_responses_sse_event(&normalized)
                    .map_err(|error| error.to_string())?;
                observation.record_typed_object_type("responses", &semantic.protocol.event_type)?;
                observation.record_provider_event_json(&semantic.to_normalized_value())?;
            }
            V3HubEntryProtocol::OpenAiChat => {
                let semantic = crate::hub_v1::classify_v3_openai_chat_sse_chunk(event)
                    .map_err(|error| error.to_string())?;
                observation.record_typed_object_type("openai_chat", &semantic.protocol.object)?;
                observation.record_provider_event_json(&semantic.to_normalized_value())?;
            }
            V3HubEntryProtocol::Anthropic | V3HubEntryProtocol::Gemini => {
                // These client projections remain outside the current Responses/Chat
                // migration scope. They still use the independent transport object;
                // their protocol semantic migration is a later owner transition.
                observation.record_provider_event_json(event)?;
                if matches!(protocol, V3HubEntryProtocol::Gemini)
                    && crate::hub_v1::v3_gemini_prompt_feedback_is_terminal(event)
                {
                    observation
                        .record_semantic_terminal(crate::hub_v1::V3RuntimeSemanticTerminal::Success)?;
                }
            }
        }
    }
    Ok(())
}
