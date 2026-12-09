//! relay 统一主循环骨架（大骨架）。
//!
//! 设计契约（Jason 2026-08-08）：
//! - 所有 relay 协议（responses / anthropic / openai_chat / gemini）共享同一个主循环
//!   `execute_v3_relay_runtime_core<C, T>`，协议差异收敛到 [`V3RelayProtocolCodec`]；
//! - 生命周期（VR 重试 loop、错误策略循环、provider action recovery、SSE unfold）只存在于
//!   骨架；骨架上的逻辑（共享辅助、codec 方法）不自己管理生命周期；
//! - 禁止在骨架中出现协议字段名 / provider 特例；新增协议只需实现 codec。
//!
//! 里程碑 2：trait + 骨架。SSE 状态机（协议特定）经 [`V3RelayProtocolCodec::project_sse`]
//! 收敛；JSON 响应链（resp01->02->03->04->05->06）经 `project_json_response` 收敛。

use super::relay_runtime_shared::{
    provider_response_governance_failure, relay_handoff_entry_state,
};
use super::*;
use crate::nodes::{V3AttemptStoreError, V3CommittedClientSseBuilder};
use crate::operation_runner::plan_execution::{
    prepare_attempt_planning, V3PlanExecutionModePolicy, V3PlanExecutionStop,
    V3PlanExecutionTargetSource, PLANNING_RESIDENCE_DEADLINE_EXCEEDED,
};
use crate::operation_runner::provider_request::run_provider_request_outbound;
use crate::provider_failure_runtime_policy::{
    v3_relay_provider_policy_now_epoch_ms, v3_relay_provider_target_selection_sample,
    V3ProviderFailureRuntimeHealth, V3RelayProviderFailurePolicyContext,
    V3RelayProviderFailurePolicyState,
};
use futures_util::StreamExt;
use routecodex_v3_config::V3Config05ManifestPublished;
use routecodex_v3_error::V3ProviderFailureSessionScope;
use routecodex_v3_provider_responses::{
    ResponsesTransport, V3ProviderError, V3ProviderRequestHeader, V3ProviderResponseBody,
    V3ProviderSseStream,
};
use serde_json::Value;
use std::sync::{Arc, Mutex};

enum V3RelayAttemptCollectFailure {
    ResponseGovernance(V3HubRelayResponseError),
    ProviderResponseBody(String),
    ProviderTransport(String),
    ClientDisconnect,
    LocalStore(V3AttemptStoreError),
    Observation(String),
}

fn frame_projected_sse_attempt(
    protocol: V3HubProviderWireProtocol,
    committed: V3CommittedClientSseBuilder,
) -> Result<V3RelayCommittedSseStream, V3RelayAttemptCollectFailure> {
    let empty = || {
        V3RelayAttemptCollectFailure::ResponseGovernance(
            V3HubRelayResponseError::GovernedAttemptEmpty,
        )
    };
    let (final_event, mut facts) = projected_sse_frame_input(protocol, committed.frames())
        .map_err(|reason| {
            V3RelayAttemptCollectFailure::ResponseGovernance(
                V3HubRelayResponseError::ProviderCompatFailed { reason },
            )
        })?
        .ok_or_else(empty)?;
    crate::operation_runner::response::ResponseStage::Frame
        .run(
            final_event,
            move |final_event| {
                facts.observe_event(protocol, &final_event);
                if !facts.has_deliverable_business_content() {
                    return Err(empty());
                }
                let stream = committed
                    .seal_after_validated_terminal()
                    .map_err(V3RelayAttemptCollectFailure::LocalStore)?;
                Ok((final_event, stream))
            },
            |reason| {
                V3RelayAttemptCollectFailure::ResponseGovernance(
                    V3HubRelayResponseError::ClientFrameFailed { reason },
                )
            },
        )
        .map(|(_, stream)| stream)
}

pub(super) fn guard_v3_relay_sse_payload(
    request_id: &str,
    provider_id: &str,
    stream: V3ProviderSseStream,
    budget: &crate::nodes::V3AttemptBudget,
    failure: Arc<Mutex<Option<V3AttemptStoreError>>>,
) -> V3ProviderSseStream {
    let request_id = request_id.to_string();
    let provider_id = provider_id.to_string();
    let reservation = budget.reserve_payload();
    Box::pin(futures_util::stream::unfold(
        Some((stream, reservation, 0)),
        move |state| {
            let failure = Arc::clone(&failure);
            let request_id = request_id.clone();
            let provider_id = provider_id.clone();
            async move {
                let (mut stream, mut reservation, mut frame_count) = state?;
                let next = stream.next().await?;
                if let Ok(chunk) = &next {
                    if !chunk.is_empty() {
                        if let Err(error) = reservation.reserve_frame(frame_count, chunk.len()) {
                            *failure.lock().unwrap_or_else(|error| error.into_inner()) =
                                Some(error);
                            return Some((
                                Err(V3ProviderError::ResponseBody {
                                    request_id,
                                    provider_id,
                                    reason:
                                        "provider collection stopped by the local attempt store"
                                            .to_string(),
                                }),
                                None,
                            ));
                        }
                        frame_count += 1;
                    }
                }
                Some((next, Some((stream, reservation, frame_count))))
            }
        },
    ))
}

/// Relay SSE 首帧守卫：provider 返回 SSE 后、投影前 await 首帧。首帧错误/空流/
/// 挂起超时 -> V3ProviderError，走 provider 失败策略(reselect 切 provider)。
/// 保证 provider SSE 错误在响应头前被捕获并切 provider，客户端无感、对话不断流。
#[cfg(test)]
async fn guard_relay_sse_first_frame(
    request_id: &str,
    provider_id: &str,
    provider_protocol: V3HubProviderWireProtocol,
    stream: routecodex_v3_provider_responses::V3ProviderSseStream,
    sse_first_frame_timeout_ms: Option<u64>,
    allow_responses_incomplete: bool,
) -> Result<routecodex_v3_provider_responses::V3ProviderSseStream, V3ProviderError> {
    guard_relay_sse_first_frame_with_elapsed(
        request_id,
        provider_id,
        provider_protocol,
        stream,
        sse_first_frame_timeout_ms,
        std::time::Duration::ZERO,
        allow_responses_incomplete,
    )
    .await
}

pub(crate) async fn guard_relay_sse_first_frame_with_elapsed(
    request_id: &str,
    provider_id: &str,
    provider_protocol: V3HubProviderWireProtocol,
    mut stream: routecodex_v3_provider_responses::V3ProviderSseStream,
    sse_first_frame_timeout_ms: Option<u64>,
    sse_first_frame_elapsed: std::time::Duration,
    allow_responses_incomplete: bool,
) -> Result<routecodex_v3_provider_responses::V3ProviderSseStream, V3ProviderError> {
    use futures_util::StreamExt;
    let mut decoder = routecodex_v3_sse::SseIncrementalDecoder::new(
        routecodex_v3_sse::SseTransportLimits::default(),
    );
    let mut consumed = Vec::new();
    let mut first_semantic_frame_seen = false;
    let first_frame_timeout = sse_first_frame_timeout_ms
        .map(std::time::Duration::from_millis)
        .ok_or_else(|| V3ProviderError::Transport {
            request_id: request_id.to_string(),
            provider_id: provider_id.to_string(),
            reason: "published provider SSE first-frame timeout is missing".to_string(),
        })?
        .saturating_sub(sse_first_frame_elapsed);
    let first_frame_deadline = tokio::time::Instant::now() + first_frame_timeout;
    let first = tokio::time::timeout_at(first_frame_deadline, stream.next())
        .await
        .map_err(|_| V3ProviderError::Transport {
            request_id: request_id.to_string(),
            provider_id: provider_id.to_string(),
            reason: "provider SSE stream did not produce a first frame within timeout".to_string(),
        })?;
    match first {
        Some(Ok(chunk)) => {
            consumed.push(chunk);
            loop {
                let chunk = consumed.last().expect("first provider SSE chunk").clone();
                let raw = routecodex_v3_sse::build_v3_sse_transport_in_01_raw_chunk(&chunk);
                let frames = decoder
                    .push(raw)
                    .map_err(|error| V3ProviderError::MalformedSse {
                        request_id: request_id.to_string(),
                        provider_id: provider_id.to_string(),
                        reason: error.to_string(),
                    })?;
                for frame in frames {
                    let data = crate::hub_v1::normalize_v3_provider_sse_json_data_for_event_name(
                        provider_protocol,
                        frame.frame().fields(),
                    )
                    .map_err(|reason| V3ProviderError::MalformedSse {
                        request_id: request_id.to_string(),
                        provider_id: provider_id.to_string(),
                        reason,
                    })?;
                    if data.trim() == "[DONE]"
                        || crate::hub_v1::is_v3_provider_sse_transport_keepalive_data(&data)
                    {
                        continue;
                    }
                    if allow_responses_incomplete
                        && provider_protocol == V3HubProviderWireProtocol::Responses
                    {
                        let terminal = serde_json::from_str::<Value>(&data).ok();
                        if terminal
                            .as_ref()
                            .and_then(|event| event.get("type"))
                            .and_then(Value::as_str)
                            == Some("response.incomplete")
                            && matches!(
                                terminal.as_ref().and_then(|event| {
                                    event
                                        .pointer("/response/incomplete_details/reason")
                                        .or_else(|| event.pointer("/incomplete_details/reason"))
                                        .and_then(Value::as_str)
                                }),
                                Some("max_output_tokens" | "content_filter")
                            )
                        {
                            first_semantic_frame_seen = true;
                            break;
                        }
                    }
                    let outcome =
                        crate::hub_v1::classify_v3_provider_sse_json_data(provider_protocol, &data)
                            .map_err(|error| V3ProviderError::MalformedSse {
                                request_id: request_id.to_string(),
                                provider_id: provider_id.to_string(),
                                reason: error,
                            })?;
                    match outcome {
                        Some(crate::hub_v1::V3ProviderResponsesJsonFrameOutcome::StartClientStream) => {
                            first_semantic_frame_seen = true;
                            break;
                        }
                        Some(
                            crate::hub_v1::V3ProviderResponsesJsonFrameOutcome::Terminal
                            | crate::hub_v1::V3ProviderResponsesJsonFrameOutcome::TerminalWithoutOutput,
                        ) => {
                            first_semantic_frame_seen = true;
                            break;
                        }
                        Some(crate::hub_v1::V3ProviderResponsesJsonFrameOutcome::Failure {
                            code,
                            message,
                        }) => {
                            return Err(V3ProviderError::MalformedSse {
                                request_id: request_id.to_string(),
                                provider_id: provider_id.to_string(),
                                reason: format!("provider emitted {code}: {message}"),
                            });
                        }
                        Some(
                            crate::hub_v1::V3ProviderResponsesJsonFrameOutcome::ContinueBuffering,
                        )
                        | None => {}
                    }
                }
                if first_semantic_frame_seen {
                    break;
                }
                let next = tokio::time::timeout_at(first_frame_deadline, stream.next())
                    .await
                    .map_err(|_| V3ProviderError::Transport {
                        request_id: request_id.to_string(),
                        provider_id: provider_id.to_string(),
                        reason: "provider SSE stream did not produce a semantic first frame within timeout".to_string(),
                    })?;
                match next {
                    Some(Ok(next_chunk)) => consumed.push(next_chunk),
                    Some(Err(error)) => return Err(error),
                    None => {
                        return Err(V3ProviderError::Transport {
                            request_id: request_id.to_string(),
                            provider_id: provider_id.to_string(),
                            reason: "provider SSE stream ended before semantic first frame"
                                .to_string(),
                        });
                    }
                }
            }
            // 预检期间消费的 chunks 原样重放；协议来源是已完成的 provider 路由决策。
            let replay = futures_util::stream::iter(consumed.into_iter().map(Ok)).chain(stream);
            Ok(Box::pin(replay))
        }
        Some(Err(error @ V3ProviderError::ClientDisconnect { .. })) => Err(error),
        Some(Err(error)) => Err(error),
        None => Err(V3ProviderError::Transport {
            request_id: request_id.to_string(),
            provider_id: provider_id.to_string(),
            reason: "provider SSE stream ended before first frame".to_string(),
        }),
    }
}

/// The residence deadline can end the wait for the first provider frame.
/// Once frames arrive, the idle guard owns the read boundary.
pub(crate) fn guard_v3_provider_sse_attempt_deadline(
    request_id: &str,
    provider_id: &str,
    stream: routecodex_v3_provider_responses::V3ProviderSseStream,
    deadline: std::time::Instant,
) -> routecodex_v3_provider_responses::V3ProviderSseStream {
    let request_id = request_id.to_string();
    let provider_id = provider_id.to_string();
    Box::pin(futures_util::stream::unfold(
        (stream, Some(deadline), false),
        move |(mut stream, deadline, timed_out)| {
            let request_id = request_id.clone();
            let provider_id = provider_id.clone();
            async move {
                if timed_out {
                    return None;
                }
                let next = match deadline {
                    Some(deadline) => tokio::time::timeout_at(deadline.into(), stream.next()).await,
                    None => Ok(stream.next().await),
                };
                match next {
                    Ok(Some(chunk)) => Some((chunk, (stream, None, false))),
                    Ok(None) => None,
                    Err(_) => Some((
                        Err(V3ProviderError::Transport {
                            request_id,
                            provider_id,
                            reason: "provider SSE attempt exceeded the request residence deadline before the first frame".to_string(),
                        }),
                        (stream, None, true),
                    )),
                }
            }
        },
    ))
}

fn sse_chunk_has_non_keepalive_frame(
    decoder: &mut routecodex_v3_sse::SseIncrementalDecoder,
    chunk: &[u8],
) -> bool {
    let raw = routecodex_v3_sse::build_v3_sse_transport_in_01_raw_chunk(chunk);
    let Ok(frames) = decoder.push(raw) else {
        // Defer SSE framing errors to the downstream protocol decoder so it owns classification.
        return true;
    };
    for frame in frames {
        if crate::hub_v1::SseStreamTransducer::is_transport_keepalive(
            crate::hub_v1::V3HubProviderWireProtocol::Responses,
            frame.frame().fields(),
        ) {
            continue;
        }
        let data = crate::hub_v1::collect_v3_provider_sse_json_data(frame.frame().fields());
        let trimmed = data.trim();
        if trimmed.is_empty() || crate::hub_v1::is_v3_provider_sse_transport_keepalive_data(trimmed)
        {
            continue;
        }
        if serde_json::from_str::<Value>(trimmed)
            .ok()
            .and_then(|value| {
                value
                    .get("type")
                    .and_then(Value::as_str)
                    .map(ToOwned::to_owned)
            })
            .as_deref()
            == Some("ping")
        {
            continue;
        }
        return true;
    }
    false
}

pub(crate) fn guard_v3_provider_sse_idle(
    request_id: &str,
    provider_id: &str,
    stream: routecodex_v3_provider_responses::V3ProviderSseStream,
    idle_timeout: std::time::Duration,
) -> routecodex_v3_provider_responses::V3ProviderSseStream {
    guard_v3_provider_sse_idle_with_first_frame_elapsed(
        request_id,
        provider_id,
        stream,
        idle_timeout,
        std::time::Duration::ZERO,
    )
}

pub(crate) fn guard_v3_provider_sse_idle_with_first_frame_elapsed(
    request_id: &str,
    provider_id: &str,
    stream: routecodex_v3_provider_responses::V3ProviderSseStream,
    idle_timeout: std::time::Duration,
    first_frame_elapsed: std::time::Duration,
) -> routecodex_v3_provider_responses::V3ProviderSseStream {
    use futures_util::StreamExt;
    let request_id = request_id.to_string();
    let provider_id = provider_id.to_string();
    let initial_budget = idle_timeout.saturating_sub(first_frame_elapsed);
    let initial_deadline = Some(tokio::time::Instant::now() + initial_budget);
    let decoder = routecodex_v3_sse::SseIncrementalDecoder::new(
        routecodex_v3_sse::SseTransportLimits::default(),
    );
    Box::pin(futures_util::stream::unfold(
        (stream, false, initial_deadline, decoder),
        move |(mut stream, timed_out, mut first_frame_deadline, mut decoder)| {
            let request_id = request_id.clone();
            let provider_id = provider_id.clone();
            async move {
                if timed_out {
                    return None;
                }
                let next = match first_frame_deadline {
                    Some(deadline) => tokio::time::timeout_at(deadline, stream.next()).await,
                    None => tokio::time::timeout(idle_timeout, stream.next()).await,
                };
                match next {
                    Ok(Some(Ok(chunk))) => {
                        if first_frame_deadline.is_some()
                            && sse_chunk_has_non_keepalive_frame(&mut decoder, &chunk)
                        {
                            first_frame_deadline = None;
                        }
                        Some((Ok(chunk), (stream, false, first_frame_deadline, decoder)))
                    }
                    Ok(Some(Err(error))) => {
                        Some((Err(error), (stream, false, first_frame_deadline, decoder)))
                    }
                    Ok(None) => None,
                    Err(_) => Some((
                        Err(V3ProviderError::Transport {
                            request_id: request_id.clone(),
                            provider_id: provider_id.clone(),
                            reason: format!(
                                "provider SSE stream idle timeout (no frame within {}ms)",
                                idle_timeout.as_millis()
                            ),
                        }),
                        (stream, true, first_frame_deadline, decoder),
                    )),
                }
            }
        },
    ))
}

#[cfg(test)]
pub(crate) use super::relay_runtime_shared::v3_relay_transport_response_timeout;
pub(crate) use super::relay_runtime_shared::{
    bind_v3_selected_business_auth_kind, v3_provider_sse_idle_timeout,
    v3_relay_transport_send_timeout, V3RelayCoreError,
};

/// 单次执行完成后，codec 从治理后响应里发布的 Chat Process 事实与治理后
/// canonical payload。它只服务共享续杯策略：`facts` 是策略的四项输入，
/// `finalized_response` 用于构造续请求历史与合并前几轮业务项。任何字段都不进入
/// 业务 metadata。
#[derive(Debug, Clone)]
pub(crate) struct V3RelayChatProcessRound {
    pub(crate) facts: super::resp_chat_process_03_governed::V3ChatProcessGovernedFacts,
    /// 本次执行是否到达 completed 终态。
    pub(crate) response_completed: bool,
    /// 本次执行治理后的 canonical payload（仅本次执行，未合并前几轮）。
    pub(crate) finalized_response: Value,
}

/// 交给 Direct 继续执行时，本请求已经真实失败/占用的候选事实。
///
/// 交接后 Direct 从同一份排除集合继续，不会把已经失败的 provider 再发一次。
pub(crate) struct V3RelayHandoffAttemptState<'a> {
    pub(crate) failures: &'a std::collections::BTreeMap<String, u8>,
    pub(crate) busy_candidates: &'a std::collections::BTreeSet<String>,
    pub(crate) provider_failure_events: &'a [V3RuntimeProviderFailureObservation],
    /// 本次执行是客户端首轮还是续杯：交接后由接收方继承，否则续杯会被当作
    /// 新请求重新获得额度。
    pub(crate) request_origin_kind: crate::operation_runner::V3RequestOriginKind,
    /// 本次执行真实的客户端 JSON。续杯轮次交接时接收方必须继续用这份请求，
    /// 而不是原始客户端请求体。
    pub(crate) current_payload: &'a Value,
    /// 本次执行已产生的完整节点轨迹。
    pub(crate) trace: &'a [&'static str],
}

/// 一次执行产生的关闭证据。续杯循环在发起下一次执行前取走它，末轮交付时与
/// 前几轮一起发布。只含控制侧事实，不含业务载荷。
#[derive(Default)]
pub(crate) struct V3RelayRefillRoundEvidence {
    pub(crate) trace: Vec<&'static str>,
    pub(crate) attempts: Option<usize>,
    pub(crate) failures: Vec<V3RuntimeProviderFailureObservation>,
}

/// 单个客户端请求的续杯载体，由入口调用方创建一次并在该请求的每次执行间复用，
/// 因此连续续杯额度不会在轮间被重置。骨架只写 `round`，调用方只读它并决定是否
/// 发起下一次执行。
pub(crate) struct V3RelayRefillCarrier {
    pub(crate) request_origin_kind: crate::operation_runner::V3RequestOriginKind,
    pub(crate) restore_plan:
        Option<super::provider_req_compat_06_provider_compat::V3CompatRestorePlan>,
    pub(crate) active_keys: Option<Arc<routecodex_v3_target::V3ActiveKeySelectionState>>,
    pub(crate) request_execution_control: crate::nodes::V3RequestExecutionControl,
    /// 前几轮已完成的业务 output 项，按交付顺序存放。
    pub(crate) accumulated_items: Vec<Value>,
    /// 前几轮已完成执行的 usage 合计；`None` 表示还没有已合并的轮次。
    pub(crate) accumulated_usage: Option<V3RuntimeUsageSummary>,
    /// 前几轮关闭证据按发生顺序累积，最终交付时与末轮一并发布。
    pub(crate) accumulated_trace: Vec<&'static str>,
    pub(crate) accumulated_failures: Vec<V3RuntimeProviderFailureObservation>,
    pub(crate) accumulated_attempts: Option<usize>,
    /// 进入 Relay 前已经真实失败的候选：只被首次执行取用一次。
    pub(crate) initial_failures: Option<std::collections::BTreeMap<String, u8>>,
    /// 骨架在成功的 JSON 出口发布；SSE 出口与失败出口不发布。
    pub(crate) round: Option<V3RelayChatProcessRound>,
    /// 协议入口载荷：由 codec 入口填充，骨架只读。`None` 表示该协议不需要，
    /// 骨架行为与接入前完全一致（genai 三个 codec 都不设置）。
    pub(crate) entry: Option<V3RelayProtocolEntry>,
}

/// 协议入口载荷：骨架无法自行推导、且只由协议语义决定的值。骨架只负责搬运，
/// 不做解释；未设置时所有读取方都退化为接入前的行为。
#[derive(Clone)]
pub(crate) struct V3RelayProtocolEntry {
    /// 本次请求的 client identity headers。
    pub(crate) client_identity_headers: Vec<(String, String)>,
    /// 治理后 canonical 请求（响应侧投影的源请求语义证据）。
    pub(crate) provider_semantic_body: Option<Value>,
    /// compaction turn-limit 代次。
    pub(crate) compact_generation: Option<u64>,
    /// 响应侧 hook 需要的 manifest 视图（memory raw capture 开关等）。骨架在入口
    /// 填充一次，避免在响应侧接缝里改动既有签名。
    pub(crate) manifest_for_response_hooks: Option<V3Config05ManifestPublished>,
    /// 本请求的执行控制：入口从 seeds 携带时由骨架复用，不新建第二份额度。
    pub(crate) request_execution_control: Option<crate::nodes::V3RequestExecutionControl>,
    /// 本次执行的请求来源：续杯必须保持 InternalFollowup，否则会被当作新客户端
    /// 请求并重新获得续杯额度。
    pub(crate) request_origin_kind: Option<crate::operation_runner::V3RequestOriginKind>,
    /// 响应侧 hook 需要的 server id。
    pub(crate) server_id_for_response_hooks: String,
    /// 响应侧 hook 需要的 session id。
    pub(crate) session_id_for_response_hooks: String,
    /// 请求侧图像历史（Responses 用它做历史图像投影）。
    pub(crate) image_history_for_request: Option<crate::image_history::V3ImageHistoryView>,
    /// 响应侧 hook 需要的 namespace 注册表。
    pub(crate) namespace_registry_for_response_hooks:
        provider_compat_core::namespace_tools::NamespaceToolIdentityRegistry,
    /// Custom tool identity for the current outbound attempt.
    pub(crate) custom_tool_function_binding:
        Option<provider_compat_core::CustomToolFunctionBinding>,
    /// 本轮已选定目标（失败出口的 observability 由它派生，骨架每轮刷新）。
    pub(crate) selected_for_observability:
        Option<routecodex_v3_target::V3Target10ConcreteProviderSelected>,
    /// Set only at the existing Inbound02 boundary; carried back to the protocol entry.
    pub(crate) inbound_normalization_failed: bool,
    pub(crate) attempt_drop_context: Option<crate::projection_drop_log::V3ProjectionDropContext>,
    pub(crate) provider_failure_event_sink: Option<super::V3RuntimeProviderFailureEventSink>,
    pub(crate) route_selection_event_sink: Option<super::V3RuntimeRouteSelectionEventSink>,
}

impl Default for V3RelayProtocolEntry {
    fn default() -> Self {
        Self {
            client_identity_headers: Vec::new(),
            provider_semantic_body: None,
            compact_generation: None,
            manifest_for_response_hooks: None,
            image_history_for_request: None,
            request_execution_control: None,
            request_origin_kind: None,
            server_id_for_response_hooks: String::new(),
            session_id_for_response_hooks: String::new(),
            namespace_registry_for_response_hooks: Default::default(),
            custom_tool_function_binding: None,
            selected_for_observability: None,
            inbound_normalization_failed: false,
            attempt_drop_context: None,
            provider_failure_event_sink: None,
            route_selection_event_sink: None,
        }
    }
}

/// 把已缓冲的 SSE 原始帧还原成 provider 事件流（供协议自己的物化器消费）。
pub(crate) fn buffered_sse_chunks_stream(chunks: Vec<Vec<u8>>) -> V3ProviderSseStream {
    Box::pin(futures_util::stream::iter(
        chunks
            .into_iter()
            .map(|chunk| Ok(bytes::Bytes::from(chunk))),
    ))
}

/// 发布本次执行完成后可供共享续杯策略使用的事实与治理后 canonical payload。
///
/// codec 在治理完成后、投影到客户端协议之前调用；这是骨架与入口读取 round 的
/// 唯一来源，失败出口与 SSE 出口不调用它。
///
/// `source_terminal_completed`：源终态标记。JSON 出口的源终态只是传输层标记，
/// 并不等价于业务完成，因此完成判定优先读治理后 canonical 的 `status`；该标记只
/// 作为补充信号，保证 SSE 物化路径同样能给出 completed 事实。
pub(crate) fn build_v3_relay_chat_process_round(
    governed: &super::resp_chat_process_03_governed::V3HubRespChatProcess03Governed,
    has_source_summary: bool,
    source_terminal_completed: bool,
) -> V3RelayChatProcessRound {
    let finalized_response = governed.finalized_payload().clone();
    let governed_completed = finalized_response
        .get("status")
        .and_then(Value::as_str)
        .map(str::trim)
        == Some("completed");
    V3RelayChatProcessRound {
        facts: super::resp_chat_process_03_governed::V3ChatProcessGovernedFacts {
            has_tool_calls: governed.previous.has_native_anthropic_search_result()
                || !super::resp_chat_process_03_governed::collect_v3_governed_response_tool_calls(
                    &finalized_response,
                )
                .is_empty(),
            has_source_summary,
        },
        response_completed: governed_completed || source_terminal_completed,
        finalized_response,
    }
}

pub(crate) struct V3RelayRequestOutboundGraphResult<
    T = routecodex_v3_provider_responses::V3Transport13ResponsesHttpRequest,
> {
    pub(crate) restore_plan:
        Option<super::provider_req_compat_06_provider_compat::V3CompatRestorePlan>,
    pub(crate) transport_request: T,
    pub(crate) opencode_zen_tcm_bridge:
        Option<provider_compat_core::opencode_zen_tcm::OpencodeZenTcmBridgeBinding>,
    pub(crate) custom_tool_function_binding:
        Option<provider_compat_core::CustomToolFunctionBinding>,
    pub(crate) namespace_registry:
        provider_compat_core::namespace_tools::NamespaceToolIdentityRegistry,
    pub(crate) upstream_requires_sse: bool,
}

pub(crate) enum V3RelayRequestGraphError {
    Projection(super::V3ProviderCompatError),
    Compat(super::V3ProviderCompatError),
    Wire(super::V3ProviderReqOutbound08Error),
    Transport(String),
    Target(String),
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn run_v3_relay_request_outbound_graph(
    req06: super::V3HubReqTarget06Resolved,
    manifest: &V3Config05ManifestPublished,
    provider_wire_protocol: super::V3HubProviderWireProtocol,
    transport_intent: super::V3HubTransportIntent,
    request_id: &str,
    drop_context: &crate::projection_drop_log::V3ProjectionDropContext,
    expected_provider_type: Option<&str>,
    header_overrides: Vec<V3ProviderRequestHeader>,
    trace: &mut Vec<&'static str>,
) -> Result<V3RelayRequestOutboundGraphResult, V3RelayRequestGraphError> {
    let input = req06.previous.governed_payload().clone();
    // This lookup only carries manifest data. The Compat stage consumes its
    // result after projection, preserving the first failure and typed owner.
    let target = super::relay_runtime_shared::provider_target(
        manifest,
        &req06.selected_target,
        expected_provider_type,
    );
    let stream_intent = (provider_wire_protocol == super::V3HubProviderWireProtocol::Gemini)
        .then_some(match transport_intent {
            super::V3HubTransportIntent::Json => {
                routecodex_v3_provider_responses::V3ResponsesStreamIntent::Json
            }
            super::V3HubTransportIntent::Sse => {
                routecodex_v3_provider_responses::V3ResponsesStreamIntent::Sse
            }
        });

    let observe = manifest.debug.snapshots || manifest.debug.codex_samples;
    let drop_context = drop_context.clone();
    let request_id = request_id.to_string();
    let mut graph_trace = Vec::new();
    let output = run_provider_request_outbound(
        input,
        move |payload| {
            let mut request =
                super::project_relay_provider_request(req06, provider_wire_protocol, payload)
                    .map_err(V3RelayRequestGraphError::Projection)?;
            let payload =
                Arc::unwrap_or_clone(std::mem::take(&mut request.standard_provider_payload.0));
            Ok((payload, request))
        },
        move |payload, request| {
            let target = target.map_err(V3RelayRequestGraphError::Target)?;
            let projected = super::adjust_relay_provider_request(request, payload)
                .map_err(V3RelayRequestGraphError::Compat)?;
            let mut request = super::provider_req_compat_06_drop::record_projected_drops(
                &drop_context,
                projected,
            );
            let payload = Arc::unwrap_or_clone(std::mem::take(&mut request.payload.0));
            Ok((payload, (request, target)))
        },
        move |payload, (mut request, target)| {
            let restore_plan = request.restore_plan.take();
            let opencode_zen_tcm_bridge = request.opencode_zen_tcm_bridge.take();
            let custom_tool_function_binding = request.custom_tool_function_binding().cloned();
            let namespace_registry = request.namespace_registry.clone();
            let upstream_requires_sse = super::v3_provider_profile_requires_upstream_sse(
                target.compatibility_profile.as_deref(),
            );
            let mut wire = super::encode_relay_provider_wire(
                request,
                request_id,
                target,
                stream_intent,
                payload,
            )
            .map_err(V3RelayRequestGraphError::Wire)?;
            let payload = std::mem::take(wire.wire.body_mut());
            Ok((
                payload,
                V3RelayRequestOutboundGraphResult {
                    restore_plan,
                    transport_request: wire,
                    opencode_zen_tcm_bridge,
                    custom_tool_function_binding,
                    namespace_registry,
                    upstream_requires_sse,
                },
            ))
        },
        move |payload, output| {
            let V3RelayRequestOutboundGraphResult {
                transport_request: wire,
                restore_plan,
                opencode_zen_tcm_bridge,
                custom_tool_function_binding,
                namespace_registry,
                upstream_requires_sse,
            } = output;
            let context = super::provider_compat_shared::V3ProviderWireTransportContext::from_wire(
                &wire.wire,
            );
            let mut transport_request =
                super::provider_compat_shared::construct_provider_transport_request(
                    wire.protocol,
                    context,
                    payload,
                    header_overrides,
                    true,
                )
                .map_err(V3RelayRequestGraphError::Transport)?;
            let payload = std::mem::take(transport_request.body_mut());
            Ok((
                payload,
                V3RelayRequestOutboundGraphResult {
                    transport_request,
                    restore_plan,
                    opencode_zen_tcm_bridge,
                    custom_tool_function_binding,
                    namespace_registry,
                    upstream_requires_sse,
                },
            ))
        },
        V3RelayRequestGraphError::Target,
        Some(&mut graph_trace),
    );
    for stage in graph_trace {
        if observe {
            trace.push(stage);
        }
        match stage {
            "project_standard_provider_request" => trace.push("V3HubReqOutbound07ProviderSemantic"),
            "adjust_provider_private_request" => trace.push("ProviderReqCompat06ProviderCompat"),
            "encode_provider_wire" => trace.push("V3ProviderReqOutbound08WirePayload"),
            _ => {}
        }
    }
    let (payload, mut output) = output?;
    *output.transport_request.body_mut() = payload;
    Ok(output)
}

pub(crate) enum V3RelayResponseGraphInput {
    Raw(super::V3ProviderRespInbound01Raw),
    RawForSse(super::V3ProviderRespInbound01Raw),
    Normalized(super::V3HubRespInbound02Normalized),
    NormalizedForSse(super::V3HubRespInbound02Normalized),
}

pub(crate) fn run_v3_relay_response_json_graph<E, FNorm, FGov, FProj, FFrame>(
    input: V3RelayResponseGraphInput,
    trace: &mut Vec<&'static str>,
    normalize: FNorm,
    govern: FGov,
    project: FProj,
    frame: FFrame,
    map_compat_err: fn(super::V3ProviderCompatError) -> E,
    map_runner_err: fn(String) -> E,
) -> Result<Value, E>
where
    E: std::fmt::Display + Send + 'static,
    FNorm: FnOnce(
            super::ProviderRespCompat02ProviderCompat,
        ) -> Result<super::V3HubRespInbound02Normalized, E>
        + Send
        + 'static,
    FGov: FnOnce(
            super::V3HubRespInbound02Normalized,
        ) -> Result<super::V3HubRespChatProcess03Governed, E>
        + Send
        + 'static,
    FProj: FnOnce(Value) -> Result<Value, E> + Send + 'static,
    FFrame: FnOnce(Value) -> Result<Value, String> + Send + Sync + 'static,
{
    struct State<E> {
        resp01: Option<super::V3ProviderRespInbound01Raw>,
        compat: Option<super::ProviderRespCompat02ProviderCompat>,
        resp02: Option<super::V3HubRespInbound02Normalized>,
        trace: Vec<&'static str>,
        typed_error: Option<E>,
    }

    let frame_at_commit = matches!(
        &input,
        V3RelayResponseGraphInput::RawForSse(_) | V3RelayResponseGraphInput::NormalizedForSse(_)
    );
    let (initial_payload, resp01, resp02, normalize) = match input {
        V3RelayResponseGraphInput::Raw(mut raw) | V3RelayResponseGraphInput::RawForSse(mut raw) => {
            (
                Arc::unwrap_or_clone(std::mem::take(&mut raw.payload.0)),
                Some(raw),
                None,
                Some(normalize),
            )
        }
        V3RelayResponseGraphInput::Normalized(mut normalized)
        | V3RelayResponseGraphInput::NormalizedForSse(mut normalized) => {
            let payload = Arc::unwrap_or_clone(std::mem::take(normalized.provider_payload_mut()));
            (payload, None, Some(normalized), None)
        }
    };

    let state = Arc::new(Mutex::new(State {
        resp01,
        compat: None,
        resp02,
        trace: Vec::new(),
        typed_error: None,
    }));

    let s1 = Arc::clone(&state);
    let s2 = Arc::clone(&state);
    let s3 = Arc::clone(&state);
    let s4 = Arc::clone(&state);
    let is_raw = normalize.is_some();
    let mut operators: Vec<Box<dyn pipeline_runtime::Operator>> = if let Some(normalize) = normalize
    {
        vec![
        Box::new(super::provider_resp_compat_02_provider_compat::AdjustProviderPrivateResponseGraphOperator::new(
            move |payload| {
                let mut g = s1
                    .lock()
                    .map_err(|_| "relay response state poisoned".to_string())?;
                let mut resp01 = g.resp01.take().ok_or_else(|| "resp01 missing".to_string())?;
                resp01.payload.0 = Arc::new(payload);
                let mut compat =
                    match super::provider_resp_compat_02_provider_compat::build_provider_resp_compat_02_from_v3_provider_resp_inbound_01(
                        resp01,
                    ) {
                        Ok(v) => v,
                        Err(err) => {
                            let typed = map_compat_err(err);
                            let msg = typed.to_string();
                            g.typed_error = Some(typed);
                            return Err(msg);
                        }
                    };
                let compat_payload = Arc::unwrap_or_clone(std::mem::take(&mut compat.previous.payload.0));
                g.compat = Some(compat);
                g.trace.push("ProviderRespCompat02ProviderCompat");
                Ok(compat_payload)
            },
        )),
        Box::new(super::resp_inbound_02_normalized::NormalizeProviderResponseGraphOperator::new(
            move |payload| {
                let mut g = s2
                    .lock()
                    .map_err(|_| "relay response state poisoned".to_string())?;
                let mut compat = g.compat.take().ok_or_else(|| "compat response missing".to_string())?;
                compat.previous.payload.0 = Arc::new(payload);
                let mut resp02 = match normalize(compat) {
                    Ok(v) => v,
                    Err(err) => {
                        let msg = err.to_string();
                        g.typed_error = Some(err);
                        return Err(msg);
                    }
                };
                let out = Arc::unwrap_or_clone(std::mem::take(resp02.provider_payload_mut()));
                g.resp02 = Some(resp02);
                g.trace.push("V3HubRespInbound02Normalized");
                Ok(out)
            },
        )),
        ]
    } else {
        Vec::new()
    };
    let closeout: Vec<Box<dyn pipeline_runtime::Operator>> = vec![
        Box::new(
            super::resp_chat_process_03_governed::GovernChatResponseGraphOperator::new(
                move |payload| {
                    let mut g = s3
                        .lock()
                        .map_err(|_| "relay response state poisoned".to_string())?;
                    let mut resp02 = g
                        .resp02
                        .take()
                        .ok_or_else(|| "resp02 missing".to_string())?;
                    *resp02.provider_payload_mut() = Arc::new(payload);
                    let mut resp03 = match govern(resp02) {
                        Ok(v) => v,
                        Err(err) => {
                            let msg = err.to_string();
                            g.typed_error = Some(err);
                            return Err(msg);
                        }
                    };
                    let out = Arc::unwrap_or_clone(std::mem::take(
                        resp03.previous.provider_payload_mut(),
                    ));
                    g.trace.push("V3HubRespChatProcess03Governed");
                    Ok(out)
                },
            ),
        ),
        Box::new(
            super::resp_outbound_05_client_semantic::InverseProjectClientResponseOperator::new(
                move |payload| {
                    let mut g = s4
                        .lock()
                        .map_err(|_| "relay response state poisoned".to_string())?;
                    let projected = match project(payload) {
                        Ok(v) => v,
                        Err(err) => {
                            let msg = err.to_string();
                            g.typed_error = Some(err);
                            return Err(msg);
                        }
                    };
                    g.trace.push("V3HubRespOutbound05ClientSemantic");
                    Ok(projected)
                },
            ),
        ),
    ];

    operators.extend(closeout);
    if !frame_at_commit {
        operators.push(Box::new(
            super::server_resp_outbound_06_client_frame::FrameCommittedClientResponseJsonOperator::new(frame),
        ));
    }
    let graph_result = if frame_at_commit {
        crate::operation_runner::run_precompiled_response_projection_graph(
            initial_payload,
            operators,
            is_raw,
        )
    } else if is_raw {
        crate::operation_runner::run_precompiled_response_graph(initial_payload, operators)
    } else {
        crate::operation_runner::run_precompiled_normalized_response_graph(
            initial_payload,
            operators,
        )
    };
    let mut g = state
        .lock()
        .map_err(|_| map_runner_err("relay response state poisoned".to_string()))?;
    trace.extend(g.trace.iter().copied());
    match graph_result {
        Ok(client_payload) => {
            if !frame_at_commit {
                trace.push("V3ServerRespOutbound06ClientFrame");
            }
            Ok(client_payload)
        }
        Err(err) => Err(g
            .typed_error
            .take()
            .unwrap_or_else(|| map_runner_err(err.to_string()))),
    }
}

pub(crate) type V3RelayBufferedSseFuture<'a> = std::pin::Pin<
    Box<
        dyn std::future::Future<
                Output = Result<(Value, V3RuntimeStreamObservation), V3RelayCoreError>,
            > + Send
            + 'a,
    >,
>;

/// relay 协议 codec：协议差异的唯一收敛面。
///
/// 实现方（每个协议一个 codec）只提供协议差异方法；生命周期与编排由骨架持有。
pub(crate) trait V3RelayProtocolCodec: Sized {
    /// 协议 runtime 输出类型（如 `V3GeminiRelayRuntimeOutput`）。
    type Output;
    /// SSE provider outcome（记录 success/failure）。
    type SseOutcome;

    const ENTRY_PROTOCOL: V3HubEntryProtocol;
    const ENTRY_KIND: &'static str;
    /// 选中候选的 wire protocol（gemini 固定 Gemini；openai_chat 动态——
    /// 取决于选中 provider 的协议）。
    fn wire_protocol(
        selected: &routecodex_v3_target::V3TargetCandidate,
    ) -> Result<V3HubProviderWireProtocol, V3RelayCoreError>;
    /// provider_target 的 provider_type 校验（gemini = Some("Gemini")，其余 None）。
    const EXPECTED_PROVIDER_TYPE: Option<&'static str>;

    /// 请求侧 hook profile.
    fn request_hook_profile(
        manifest: &V3Config05ManifestPublished,
        server_id: &str,
        payload: &Value,
    ) -> Result<V3HubRequestHookProfile, V3RelayCoreError>;

    /// ReqInbound02 归一化（anthropic 特化：responses 语义轴断言 + anthropic 请求
    /// 结构归一化；其余协议用默认共享 builder）。
    fn req_inbound_02(
        req01: V3HubReqInbound01ClientRaw,
    ) -> Result<V3HubReqInbound02Normalized, V3RelayCoreError> {
        build_v3_hub_req_inbound_02_result_from_v3_hub_req_inbound_01(req01)
            .map_err(V3RelayCoreError::Target)
    }

    /// HTTP status 失败构造（错误 body 形状是协议 wire 差异：gemini/openai 原样 +
    /// 各自提取 fn；anthropic 需先转换 responses 错误形状）。
    fn provider_http_failure(status: u16, body: &[u8], provider_id: &str)
        -> V3RelayProviderFailure;

    fn provider_transport_failure(
        error: V3ProviderError,
        provider_id: &str,
    ) -> V3RelayProviderFailure {
        provider_runtime_failure(error, provider_id)
    }

    /// 从 endpoint path 提取 model。
    fn model_from_endpoint_path(endpoint_path: &str) -> Result<String, V3RelayCoreError>;
    /// 校验客户端输入 payload。
    fn validate_client_payload(payload: &Value) -> Result<(), V3RelayCoreError>;
    /// JSON 响应投影（resp01 -> 02 -> 03 -> 04 -> 05 -> 06）。
    /// `retain_response_cipher`：请求侧 VR 路由决策算好的"保留响应密文"标记（仅 gpt
    /// 单 provider 候选时为 true），响应侧 Resp03 只消费该结果。
    ///
    /// `refill`：codec 读取其中前几轮业务项与 usage，在治理后、投影前合并进本次
    /// 响应；并把本次执行的 Chat Process 事实与治理后 canonical payload 写入
    /// `refill.round`，供共享续杯策略使用。
    fn project_json_response(
        request_id: &str,
        session_id: &str,
        provider_value: Value,
        provider_wire_protocol: V3HubProviderWireProtocol,
        chat_request: &Value,
        transport_intent: V3HubTransportIntent,
        trace: &mut Vec<&'static str>,
        compatibility_profile: Option<&str>,
        retain_response_cipher: bool,
        tool_thinking_enabled: bool,
        expected_model_id: &str,
        namespace_registry: &provider_compat_core::namespace_tools::NamespaceToolIdentityRegistry,
        refill: &mut V3RelayRefillCarrier,
    ) -> Result<Value, V3RelayCoreError>;
    /// 构建 SSE provider outcome。
    fn build_sse_outcome(
        provider_health: &V3ProviderFailureRuntimeHealth,
        failure_session_scope: &V3ProviderFailureSessionScope,
        provider_id: String,
        interface_id: String,
        auth_alias: String,
        model_id: String,
        recorded: bool,
    ) -> Self::SseOutcome;
    /// SSE 流投影（协议特定 unfold 状态机；wire protocol 由骨架传入）。
    /// `retain_response_cipher`：同上，请求侧路由决策产物，响应侧 Resp03 消费。
    fn project_sse(
        request_id: &str,
        provider: V3ProviderSseStream,
        provider_wire_protocol: V3HubProviderWireProtocol,
        compatibility_profile: Option<String>,
        retain_response_cipher: bool,
        tool_thinking_enabled: bool,
        stream_observation: V3RuntimeStreamObservation,
        client_include_usage: bool,
        outcome: Self::SseOutcome,
    ) -> Result<V3RelayProjectedSseStream, V3RelayCoreError>;
    /// 组装 JSON 成功输出（observability 由骨架统一构建，codec 只负责写入
    /// 自身 Output 结构；控制语义只走 typed observability，不进 payload）。
    fn assemble_json_output(
        client_response: Value,
        trace: Vec<&'static str>,
        observability: V3RuntimeObservability,
        provider_snapshots: V3RelayProviderSnapshots,
    ) -> Self::Output;
    /// 组装 SSE 成功输出（stream_observation 供 server 在流收口后打印
    /// usage/终态；观测只读，不改写业务字节）。
    fn assemble_sse_output(
        sse: V3RelayCommittedSseStream,
        trace: Vec<&'static str>,
        observability: V3RuntimeObservability,
        stream_observation: V3RuntimeStreamObservation,
        provider_snapshots: V3RelayProviderSnapshots,
    ) -> Self::Output;
    /// 组装 provider failure 输出（terminal Error06）。
    fn assemble_failure_output(
        failure: V3RelayProviderFailure,
        trace: Vec<&'static str>,
        provider_failure_events: Vec<V3RuntimeProviderFailureObservation>,
    ) -> Self::Output;
    /// 失败交付时把骨架已备好的 provider 失败事件与已选定目标挂到协议输出上。
    /// 默认空实现（既有协议行为不变）；只在交付返回处调用一次。
    fn attach_failure_observability(
        _output: &mut Self::Output,
        _provider_failure_events: &[V3RuntimeProviderFailureObservation],
        _selected: Option<&routecodex_v3_target::V3Target10ConcreteProviderSelected>,
    ) {
    }
    /// Take this execution's closeout evidence so the bounded-refill loop can
    /// carry it into the final delivery. Default: the protocol has no refill
    /// output contract, so nothing is carried.
    fn take_refill_round_evidence(_output: &mut Self::Output) -> V3RelayRefillRoundEvidence {
        V3RelayRefillRoundEvidence::default()
    }

    /// Preserve a completed refill prefix when this execution hands the same
    /// request to another protocol runtime. Default: nothing to carry.
    fn attach_refill_prefix(
        _output: &mut Self::Output,
        _items: &[Value],
        _usage: Option<&V3RuntimeUsageSummary>,
    ) {
    }

    /// Reattach prior execution closeout evidence to a final bounded-refill
    /// output. Protocols without a refill output contract remain unchanged.
    fn attach_refill_observability(
        _output: &mut Self::Output,
        _prior_trace: &[&'static str],
        _prior_attempts: Option<usize>,
        _prior_failures: &[V3RuntimeProviderFailureObservation],
    ) {
    }

    /// request 失败 body 形状（协议 wire 差异：gemini/responses 用 error.code，
    /// openai_chat 用 error.type，anthropic 用 {"type":"error",...}）。
    /// 默认共享 code 风格；协议 codec 按 wire 覆载。
    fn request_failure_builder(
        source_stage: &'static str,
        error_type: &'static str,
        error: impl std::fmt::Display,
    ) -> V3RelayProviderFailure {
        provider_request_failure(source_stage, error_type, error)
    }

    /// 请求侧 compat 失败的协议覆载点。compat 分类（载荷边界违规 / 请求载荷非法 /
    /// 其它）是协议语义，各自对应自己的 typed Error01 source，而
    /// `request_failure_builder` 只拿得到 `Display`。默认 `None`：协议未覆写时仍走
    /// 通用 request 失败形状，行为与覆写前逐字相同。
    fn request_compat_failure(_error: V3ProviderCompatError) -> Option<V3RelayProviderFailure> {
        None
    }

    const BUFFERED_SSE_RESPONSE: bool = false;

    fn project_buffered_sse_response<'a>(
        _request_id: &'a str,
        _chunks: Vec<Vec<u8>>,
        _provider_wire_protocol: V3HubProviderWireProtocol,
        _transport_intent: V3HubTransportIntent,
        _compatibility_profile: Option<&'a str>,
        _tool_thinking_enabled: bool,
        _attempt_drop_context: &'a crate::projection_drop_log::V3ProjectionDropContext,
        _trace: &'a mut Vec<&'static str>,
        _refill: &'a mut V3RelayRefillCarrier,
    ) -> V3RelayBufferedSseFuture<'a> {
        Box::pin(async {
            Err(V3RelayCoreError::Target(
                "buffered SSE projection is not enabled for this codec".to_string(),
            ))
        })
    }

    fn buffered_sse_closeout_failure<'a>(
        _error: V3RelayCoreError,
        _chunks: Vec<Vec<u8>>,
        _request_id: &'a str,
        _provider_id: &'a str,
        _provider_wire_protocol: V3HubProviderWireProtocol,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<
                    Output = (
                        V3RelayProviderFailure,
                        Option<routecodex_v3_error::V3InternalErrorCode>,
                    ),
                > + Send
                + 'a,
        >,
    > {
        Box::pin(async move {
            (
                provider_request_failure(
                    "V3ProviderRespInbound01Raw",
                    "provider_response_error",
                    "buffered SSE closeout failed",
                ),
                None,
            )
        })
    }

    fn frame_buffered_response(
        client_response: Value,
        _transport_intent: V3HubTransportIntent,
        _attempt_budget: &crate::nodes::V3AttemptBudget,
    ) -> Result<(Value, Option<V3RelayCommittedSseStream>), V3RelayCoreError> {
        Ok((client_response, None))
    }

    fn finalize_buffered_output(
        output: Self::Output,
        _stream: Option<V3RelayCommittedSseStream>,
        _stream_observation: Option<V3RuntimeStreamObservation>,
    ) -> Self::Output {
        output
    }

    fn json_projection_failure(
        error: V3RelayCoreError,
        request_id: &str,
        provider_id: &str,
    ) -> (
        V3RelayProviderFailure,
        Option<routecodex_v3_error::V3InternalErrorCode>,
    ) {
        provider_response_governance_failure(error, request_id, provider_id)
    }

    // --- 入口与尝试记账接缝 ---------------------------------------------
    //
    // 每个接缝的默认实现就是接入前的骨架现状，因此不覆载它们的 codec
    // （genai 三种协议）行为完全不变。

    /// 入口声明的允许决策模式。`None` ⇒ 规划为 `RelayOnly`（接入前现状）。
    fn entry_allowed_execution_modes(
        _manifest: &V3Config05ManifestPublished,
        _server_id: &str,
    ) -> Result<Option<Vec<String>>, V3RelayCoreError> {
        Ok(None)
    }

    /// 入口规划策略：声明了允许模式即 `DirectEntry`，否则 `RelayOnly`。
    /// 三处规划点共用这一处判定。
    fn entry_execution_mode_policy(allowed: Option<&[String]>) -> V3PlanExecutionModePolicy {
        match allowed {
            Some(allowed) => V3PlanExecutionModePolicy::DirectEntry {
                entry_protocol: Self::ENTRY_PROTOCOL,
                allowed_modes: allowed.to_vec(),
            },
            None => V3PlanExecutionModePolicy::RelayOnly {
                entry_protocol: Self::ENTRY_PROTOCOL,
            },
        }
    }

    /// 请求是否为 compaction 专用请求。默认 `false`（接入前硬编码值）。
    fn is_compaction_request(_payload: &Value) -> bool {
        false
    }

    /// 治理后 canonical 请求：响应侧投影的源请求语义证据。默认 `None`。
    fn provider_semantic_body<'a>(
        _request_outcome: &'a V3HubRelayRequestOutcome,
    ) -> Option<&'a Value> {
        None
    }

    /// 本请求的 compaction turn-limit 代次。默认不继承。
    fn compaction_generation(
        _provider_health: &V3ProviderFailureRuntimeHealth,
        _failure_session_scope: &V3ProviderFailureSessionScope,
        _request_outcome: &V3HubRelayRequestOutcome,
    ) -> Result<Option<u64>, V3RelayCoreError> {
        Ok(None)
    }

    /// 出站请求的协议入口契约（身份头注入、transport intent 校验）。
    /// 默认原样返回，骨架保持既有通用契约。
    fn apply_entry_request_contract(
        request: routecodex_v3_provider_responses::V3Transport13ResponsesHttpRequest,
        _provider_wire_protocol: V3HubProviderWireProtocol,
        _upstream_requires_sse: bool,
        _client_transport_intent: V3HubTransportIntent,
        _entry: Option<&V3RelayProtocolEntry>,
    ) -> Result<routecodex_v3_provider_responses::V3Transport13ResponsesHttpRequest, V3RelayCoreError>
    {
        Ok(request)
    }

    /// 同协议 Direct handoff：入口协议把本次候选交回 Direct 执行，Relay 侧不产生
    /// 客户端交付。默认 `None`（不早返），故既有协议行为不变。
    fn protocol_direct_handoff(
        _protocol_decision: &crate::nodes::V3Execution11ProtocolDecision,
        _original_client_payload: &Value,
        _expanded: &routecodex_v3_target::V3Target09CandidateSetExpanded,
        _request_execution_control: &crate::nodes::V3RequestExecutionControl,
        _entry: Option<&V3RelayProtocolEntry>,
        _attempt: &V3RelayHandoffAttemptState<'_>,
    ) -> Option<Self::Output> {
        None
    }

    /// 已交付尝试的协议终态动作（例如 compaction 完成后清理 turn limit）。
    /// 骨架只交付既有事实，判定与副作用归 codec。默认什么都不做。
    fn finalize_attempt(
        _provider_health: &V3ProviderFailureRuntimeHealth,
        _failure_session_scope: &V3ProviderFailureSessionScope,
        _finalized_response: &Value,
        _receipt: &crate::nodes::V3AttemptSuccessReceipt,
        _entry: Option<&V3RelayProtocolEntry>,
    ) {
    }
}

/// relay 统一主循环骨架。
///
/// 生命周期（VR 重试 loop / provider action recovery / 错误策略循环）只在本函数；
/// 骨架上的逻辑（共享辅助、codec 方法）不持有生命周期。
fn map_relay_plan_stop_to_failure<C: V3RelayProtocolCodec>(
    stop: V3PlanExecutionStop,
    request_execution_control: &mut crate::execution_control::V3RequestExecutionControl,
    last_external_http: Option<&routecodex_v3_error::V3ExternalHttpWitness>,
) -> Result<V3RelayProviderFailure, V3RelayCoreError> {
    match stop {
        V3PlanExecutionStop::Failed(source)
            if source.code == PLANNING_RESIDENCE_DEADLINE_EXCEEDED =>
        {
            let failure = C::request_failure_builder(
                source.source_stage,
                PLANNING_RESIDENCE_DEADLINE_EXCEEDED,
                &source.message,
            );
            // This local planning failure has no HTTP witness of its own.
            Ok(
                super::relay_runtime_shared::terminalize_provider_failure_with_source(
                    failure,
                    Some(source),
                    None,
                ),
            )
        }
        V3PlanExecutionStop::Failed(source) => Err(V3RelayCoreError::Target(format!(
            "{}: {}",
            source.code, source.message
        ))),
        V3PlanExecutionStop::OperatorFault(fault) => Ok(match last_external_http {
            Some(head) => terminalize_provider_failure(
                super::relay_runtime_shared::provider_operator_fault_failure(fault),
                Some(head.clone()),
            ),
            None => super::relay_runtime_shared::provider_operator_fault_failure(fault),
        }),
        V3PlanExecutionStop::Exhausted {
            exhaustion, source, ..
        } => {
            let failure = C::request_failure_builder(
                "V3Target10ConcreteProviderSelected",
                "selected_target_exhausted",
                format!(
                    "selected target exhausted after {:?}",
                    exhaustion.attempted_candidates
                ),
            );
            let (_, source, witness) =
                request_execution_control.take_failure_for_exhaustion(source);
            Ok(
                super::relay_runtime_shared::terminalize_provider_failure_with_source(
                    failure, source, witness,
                ),
            )
        }
    }
}

pub async fn execute_v3_relay_runtime_core<C, T>(
    manifest: &V3Config05ManifestPublished,
    server_id: &str,
    failure_session_scope: V3ProviderFailureSessionScope,
    request_id: &str,
    endpoint_path: &str,
    execution_mode: V3HubExecutionMode,
    payload: Value,
    transport: &T,
    provider_health: V3ProviderFailureRuntimeHealth,
    provider_header_overrides: Vec<V3ProviderRequestHeader>,
    allow_exhaustion_rescue_probe: bool,
    initial_handoff: Option<crate::V3ResponsesProtocolRelayHandoff>,
    failure_events: &mut Vec<V3RuntimeProviderFailureObservation>,
    // 请求作用域的续杯载体：控制由入口创建并在本请求的每次执行间复用，骨架只写
    // `round`。这样连续续杯额度不按执行重置，也不跨请求共享。
    refill: &mut V3RelayRefillCarrier,
) -> Result<C::Output, V3RelayCoreError>
where
    C: V3RelayProtocolCodec,
    T: ResponsesTransport,
{
    compile_v3_hub_v1_static_registry()
        .map_err(|error| V3RelayCoreError::StaticRegistry(error.to_string()))?;
    let mut trace = Vec::with_capacity(17);
    let active_keys = refill.active_keys.clone();
    // 每轮执行入口先清空上一轮的选中身份：本轮没有选中目标时不得沿用旧身份。
    if let Some(entry) = refill.entry.as_mut() {
        entry.selected_for_observability = None;
    }
    // 统一 relay timing：internal = RouteCodex 处理，external = provider 等待；
    // 只写入 typed observability，不进入 payload。
    let (runtime_timing, failed_candidates, request_local_busy_candidates, mut retry_selected) =
        relay_handoff_entry_state(initial_handoff.as_ref());
    let mut failed_candidates = super::skeleton::unified_attempt::V3UnifiedAttemptSkeleton::<
        super::skeleton::unified_attempt::V3SelectedWireDialect,
    >::new(failed_candidates, request_local_busy_candidates);
    let transport_intent = if payload.get("stream").and_then(Value::as_bool) == Some(true)
        || (C::ENTRY_PROTOCOL == V3HubEntryProtocol::Gemini
            && endpoint_path.ends_with(":streamGenerateContent"))
    {
        V3HubTransportIntent::Sse
    } else {
        V3HubTransportIntent::Json
    };
    let requested_model = C::model_from_endpoint_path(endpoint_path)?;
    // 请求侧 hook profile（Mode B web-search 等）在 req01 之前计算，避免 payload move。
    let request_hook_profile = C::request_hook_profile(manifest, server_id, &payload)?;
    let client_include_usage = payload
        .pointer("/stream_options/include_usage")
        .and_then(Value::as_bool)
        == Some(true);
    // 交接需要本轮真实请求：payload 在 ReqInbound01 之后被 move，先留句柄。
    let current_payload_for_handoff = payload.clone();
    let req01 = build_v3_hub_req_inbound_01_client_raw(
        payload,
        C::ENTRY_PROTOCOL,
        if refill.request_origin_kind
            == crate::operation_runner::V3RequestOriginKind::InternalFollowup
        {
            V3HubInvocationSource::Refill
        } else {
            V3HubInvocationSource::Client
        },
        transport_intent,
    );
    trace.push("V3HubReqInbound01ClientRaw");
    // stage-3 丢弃上下文：ReqInbound02 会用 canonical 覆盖 `payload`，此处先保留
    // 客户端原始 payload 的 Arc 句柄。
    let raw = std::sync::Arc::clone(&req01.payload.0);
    let estimated_turns = crate::nodes::estimate_history_turns(&raw, C::ENTRY_KIND);
    // 决策模式只由 codec 声明一次；三处规划共用同一份结果。
    let entry_allowed_execution_modes = C::entry_allowed_execution_modes(manifest, server_id)?;
    // compaction 判定读客户端原文，不读归一化后的 canonical 请求。
    let is_compaction_request = C::is_compaction_request(&raw);
    // 原始客户端 payload 另留一个句柄：Direct handoff 需要把它原样交回 Direct。
    let original_client_payload = std::sync::Arc::clone(&raw);
    let drop_ctx = crate::projection_drop_log::V3ProjectionDropContext::from_manifest(
        manifest, server_id, request_id, raw,
    );
    let deterministic_sample = v3_relay_provider_target_selection_sample(request_id);
    // 图像历史：协议入口经载体声明，骨架只搬运给请求侧规划。
    let image_history = refill
        .entry
        .as_ref()
        .and_then(|entry| entry.image_history_for_request.clone());
    let resolve_mode = match initial_handoff.as_ref() {
        Some(handoff) => crate::operation_runner::V3ResolveTargetExecutionMode::CapturedHandoff {
            opaque_hit: handoff.expanded.route.clone(),
            route_policy_pending: handoff.route_policy_pending.clone(),
            route_policy_scope: handoff.route_policy_scope.clone(),
        },
        None => crate::operation_runner::V3ResolveTargetExecutionMode::RelayFresh {
            manifest: std::sync::Arc::new(manifest.clone()),
            server_id: server_id.to_string(),
            entry_kind: C::ENTRY_KIND.to_string(),
            endpoint_path: endpoint_path.to_string(),
            requested_model: (C::ENTRY_PROTOCOL == V3HubEntryProtocol::Gemini)
                .then_some(requested_model),
            source_estimated_turns: Some(estimated_turns),
            is_compaction: is_compaction_request,
            deterministic_sample,
        },
    };
    use crate::operation_runner::{V3RelayRequestIngressError, V3ResolveTargetOperatorError};
    let (req02, resolved_target) = match crate::operation_runner::run_v3_relay_request_ingress(
        req01,
        |request| {
            C::validate_client_payload(&request.payload.0)?;
            C::req_inbound_02(request)
        },
        resolve_mode,
        |_| false,
        &mut trace,
    ) {
        Ok(ingress) => ingress,
        Err(V3RelayRequestIngressError::Normalize(error)) => {
            if let Some(entry) = refill.entry.as_mut() {
                entry.inbound_normalization_failed = true;
            }
            return Err(error);
        }
        Err(V3RelayRequestIngressError::Runner(error)) => {
            return Err(V3RelayCoreError::StaticRegistry(error.to_string()));
        }
        Err(V3RelayRequestIngressError::Resolve(V3ResolveTargetOperatorError::Typed(source))) => {
            return Err(V3RelayCoreError::Target(format!(
                "{}: {}",
                source.code, source.message
            )));
        }
        Err(V3RelayRequestIngressError::Resolve(V3ResolveTargetOperatorError::OperatorFault(
            fault,
        ))) => {
            return Ok(C::assemble_failure_output(
                super::relay_runtime_shared::provider_operator_fault_failure(fault),
                trace,
                std::mem::take(failure_events),
            ));
        }
    };
    let route_policy_pending = resolved_target.route_policy_pending;
    if execution_mode != V3HubExecutionMode::Relay {
        return Err(V3RelayCoreError::Target(format!(
            "relay runtime received non-relay execution mode: {execution_mode:?}"
        )));
    }
    let target_source = match initial_handoff.as_ref() {
        Some(handoff) => V3PlanExecutionTargetSource::Expanded(handoff.expanded.clone()),
        None => V3PlanExecutionTargetSource::OpaqueHit(resolved_target.opaque_hit),
    };
    // Reuse the incoming absolute deadline, including during initial planning.
    let mut request_execution_control = refill.request_execution_control.clone();
    // 本请求进入 Relay 前已失败的候选是首次执行的起点：否则同一批 provider
    // 身份会被重新发送一次。
    if let Some(initial_failures) = refill.initial_failures.take() {
        failed_candidates.extend(initial_failures);
    }
    if refill.request_origin_kind == crate::operation_runner::V3RequestOriginKind::InternalFollowup
    {
        failed_candidates.extend(
            request_execution_control
                .take_refill_excluded_candidates()
                .map_err(|error| V3RelayCoreError::Target(error.to_string()))?,
        );
    }
    let plan = prepare_attempt_planning(
        manifest,
        target_source,
        &failure_session_scope,
        &provider_health,
        active_keys.clone(),
        &failed_candidates,
        v3_relay_provider_policy_now_epoch_ms().map_err(V3RelayCoreError::Target)?,
        deterministic_sample,
        retry_selected
            .take()
            .map(crate::operation_runner::plan_execution::V3PreferredSelection::Fresh),
        C::entry_execution_mode_policy(entry_allowed_execution_modes.as_deref()),
        transport.is_offline(),
    );
    let (initial_plan, request_outcome) =
        match crate::operation_runner::plan_execution::await_v3_plan_execution_with_deadline(
            request_execution_control
                .attempt_budget()
                .residence_deadline(),
            async move {
                // 请求侧图像历史由 codec 的入口载体提供（Responses 用它做历史图像投影）。
                plan_and_govern_relay_request(req02, request_hook_profile, image_history, plan)
            },
        )
        .await
        {
            Ok(plan) => plan,
            Err(V3RelayRequestPlanningError::Govern(error)) => {
                return Err(V3RelayCoreError::Target(error.to_string()));
            }
            Err(V3RelayRequestPlanningError::Plan(stop)) => {
                let failure = map_relay_plan_stop_to_failure::<C>(
                    stop,
                    &mut request_execution_control,
                    None,
                )?;
                return Ok(C::assemble_failure_output(
                    failure,
                    trace,
                    std::mem::take(failure_events),
                ));
            }
        };
    let retained_expanded = initial_plan.expanded;
    failed_candidates.apply_plan_exclusions(initial_plan.request_local_excluded_candidates);
    let planned_execution_mode = initial_plan.execution_mode;
    // 规划同时产出 protocol_decision；骨架此前丢弃它，导致 Direct 决策不可见。
    let mut initial_admitted = Some((initial_plan.selected, initial_plan.protocol_decision));
    trace.push("V3HubReqChatProcess04Governed");
    let request_tool_thinking_enabled = request_outcome.tool_thinking_enabled();
    // 语义体与 compaction 代次：响应侧投影把它们当源请求证据，骨架只搬运。
    if let Some(entry) = refill.entry.as_mut() {
        entry.provider_semantic_body = C::provider_semantic_body(&request_outcome).cloned();
        entry.manifest_for_response_hooks = Some(manifest.clone());
        entry.server_id_for_response_hooks = server_id.to_string();
        entry.session_id_for_response_hooks = failure_session_scope.session_id().to_string();
        entry.compact_generation =
            C::compaction_generation(&provider_health, &failure_session_scope, &request_outcome)?;
    }
    let req04 = request_outcome.into_governed();
    let mut req05 = build_v3_hub_req_execution_05_from_v3_hub_req_chat_process_04(
        req04,
        planned_execution_mode,
    );
    trace.push("V3HubReqExecution05Planned");
    let mut last_external_http = None;
    let mut active_episode = None::<routecodex_v3_target::V3ActiveKeyEpisode>;
    let mut active_attempt_dispatched;
    macro_rules! active_failure {
        ($context:expr, $selected:expr, $failure:expr, $state:expr, $retry:expr, $events:expr $(,)?) => {
            active_failure!($context, $selected, $failure, $state, $retry, $events, None)
        };
        ($context:expr, $selected:expr, $failure:expr, $state:expr, $retry:expr, $events:expr, $code:expr $(,)?) => {
            async {
                let selected = $selected;
                let events = &mut *$events;
                let first_new_event = events.len();
                let sink = refill.entry.as_ref().and_then(|entry| entry.provider_failure_event_sink.clone());
                let selected_observability = build_v3_relay_observability(
                    C::ENTRY_KIND, &selected,
                    if transport_intent == V3HubTransportIntent::Sse { "sse" } else { "json" },
                );
                let result = super::relay_runtime_shared::handle_provider_failure_with_response_code_and_active_keys(
                    $context, selected, $failure, $state, $retry, events, $code,
                    active_keys.as_deref(), active_episode.as_mut(), active_attempt_dispatched,
                ).await;
                // Publish only events appended by this attempt, before the next
                // selection or terminal return. Final aggregates are not replayed.
                if let Some(sink) = sink {
                    for event in &events[first_new_event..] {
                        sink(&selected_observability, event);
                    }
                }
                result
            }
        };
    }
    let attempt_budget = request_execution_control.attempt_budget();
    let failure_context = V3RelayProviderFailurePolicyContext {
        recovery_control: Some(&request_execution_control),
        manifest,
        captured_target_09: Some(&retained_expanded),
        failure_session_scope: failure_session_scope.clone(),
        provider_health: &provider_health,
        deterministic_sample,
    };
    loop {
        let preferred_selected = retry_selected.take().map(|s| {
            crate::operation_runner::plan_execution::V3PreferredSelection::pending(
                s,
                active_episode.as_ref(),
            )
        });
        let retry_round = initial_admitted.is_none();
        let (selected, protocol_decision) = if let Some(admitted) = initial_admitted.take() {
            admitted
        } else {
            let target_resolution =
                crate::operation_runner::plan_execution::await_v3_plan_execution_with_deadline(
                    attempt_budget.residence_deadline(),
                    crate::operation_runner::plan_execution::run_v3_plan_execution_operator_with_probes_active_keys(
                        attempt_budget.clone(),
                        Arc::unwrap_or_clone(std::mem::take(&mut req05.previous.previous.previous.payload.0)),
                        manifest,
                        V3PlanExecutionTargetSource::Expanded(retained_expanded.clone()),
                        &failure_session_scope,
                        &provider_health,
                        active_keys.clone(),
                        &failed_candidates,
                        &failed_candidates.busy_candidates,
                        v3_relay_provider_policy_now_epoch_ms()
                            .map_err(V3RelayCoreError::Target)?,
                        deterministic_sample,
                        allow_exhaustion_rescue_probe,
                        preferred_selected,
                        C::entry_execution_mode_policy(entry_allowed_execution_modes.as_deref()),
                        transport.is_offline(),
                    ),
                )
                .await;
            match target_resolution {
                Ok((execution_planned_request, plan)) => {
                    req05.previous.previous.previous.payload.0 =
                        std::sync::Arc::new(execution_planned_request);
                    failed_candidates.apply_plan_exclusions(plan.request_local_excluded_candidates);
                    (plan.selected, plan.protocol_decision)
                }
                Err(stop) => {
                    let failure = map_relay_plan_stop_to_failure::<C>(
                        stop,
                        &mut request_execution_control,
                        last_external_http.as_ref(),
                    )?;
                    return Ok(C::assemble_failure_output(
                        failure,
                        trace,
                        std::mem::take(failure_events),
                    ));
                }
            }
        };
        // 每轮选定目标即登记：失败出口必须能表示本轮选中的身份，而不是等出站图
        // 成功之后才记录。无选中目标时保持 None。
        if let Some(entry) = refill.entry.as_mut() {
            entry.selected_for_observability = Some(selected.clone());
        }
        if active_episode.as_ref().map(|episode| &episode.selection)
            != selected.active_selection.as_ref()
        {
            active_episode = selected
                .active_selection
                .clone()
                .map(routecodex_v3_target::V3ActiveKeyEpisode::new);
        }
        active_attempt_dispatched = false;
        if !matches!(
            failed_candidates
                .prepare_candidate(
                    &selected,
                    &provider_health,
                    v3_relay_provider_policy_now_epoch_ms().map_err(V3RelayCoreError::Target)?,
                    attempt_budget.residence_deadline(),
                    None,
                )
                .await,
            crate::provider_failure_runtime_policy::V3RetryBackoffOutcome::Ready
        ) {
            return Err(V3RelayCoreError::Target(
                "residence_deadline_exceeded: residence deadline exceeded during retry backoff"
                    .to_string(),
            ));
        }
        // 同协议 Direct handoff：codec 判定命中的唯一落点，骨架只搬移结果。
        // 只看重选轮次：首个候选必须先真实尝试（Responses 原语义），
        // 只有失败后的重选才可能把候选交回 Direct。
        if retry_round {
            if let Some(handoff) = C::protocol_direct_handoff(
                &protocol_decision,
                &original_client_payload,
                &retained_expanded,
                &request_execution_control,
                refill.entry.as_ref(),
                &V3RelayHandoffAttemptState {
                    failures: &failed_candidates,
                    busy_candidates: &failed_candidates.busy_candidates,
                    provider_failure_events: failure_events,
                    request_origin_kind: refill.request_origin_kind,
                    current_payload: &current_payload_for_handoff,
                    trace: &trace,
                },
            ) {
                return Ok(handoff);
            }
        }
        let selected_target_provider_id = selected.candidate.provider_id.clone();
        if let Some(entry) = refill.entry.as_mut() {
            entry.attempt_drop_context = Some(
                drop_ctx
                    .clone()
                    .with_attempt_target(&selected.route.pool_id, &selected_target_provider_id),
            );
            if let Some(sink) = entry.route_selection_event_sink.as_ref() {
                let mut observability = build_v3_relay_observability(
                    C::ENTRY_KIND,
                    &selected,
                    if transport_intent == V3HubTransportIntent::Sse {
                        "sse"
                    } else {
                        "json"
                    },
                );
                observability.attempts =
                    Some(selected.attempts.saturating_add(failure_events.len()));
                observability.provider_failure_events = failure_events.clone();
                sink(&observability);
            }
        }
        let selected_target_interface_id = selected.candidate.interface_id.clone();
        let selected_target_auth_alias = selected.candidate.auth_alias.clone();
        let selected_target_model_id = selected.candidate.model_id.clone();
        let selected_target_compatibility_profile =
            selected.candidate.compatibility_profile.clone();
        // VR 路由决策时一次性算出"是否保留响应密文"标记：仅 gpt 模型且完整展开后
        // 只有单一具体候选时为 true（Codex 客户端需要 gpt 官方密文重建 reasoning
        // 历史；跨 provider 或非 gpt 场景一律不保留）。该标记经 codec 写入响应侧
        // Resp03 profile，响应侧只消费此结果，不重复判定。
        let retain_response_cipher = is_v3_retain_response_cipher(
            retained_expanded.candidates.len(),
            &selected.candidate.model_id,
        );
        let provider_wire_protocol = match C::wire_protocol(&selected.candidate) {
            Ok(protocol) => protocol,
            Err(error) => {
                let terminal_failure = active_failure!(
                    &failure_context,
                    selected,
                    C::request_failure_builder(
                        "V3ProviderTarget06WireProtocol",
                        "provider_wire_protocol_unsupported",
                        error,
                    ),
                    &mut V3RelayProviderFailurePolicyState {
                        failed_candidates: &mut failed_candidates,
                        trace: &mut trace,
                        last_external_http: &mut last_external_http,
                    },
                    &mut retry_selected,
                    failure_events,
                )
                .await
                .map_err(V3RelayCoreError::Target)?;
                if let Some(failure) = terminal_failure {
                    return Ok(C::assemble_failure_output(
                        failure,
                        trace,
                        std::mem::take(failure_events),
                    ));
                }
                continue;
            }
        };
        let req06 = build_v3_hub_req_target_06_from_v3_hub_req_execution_05(
            req05.clone(),
            V3HubTargetResolution::Routed,
            selected.candidate.clone(),
        );
        trace.push("V3HubReqTarget06Resolved");
        macro_rules! handle_provider_request_failure {
            // 已由协议自带 typed 分类装配好的失败（见 `request_compat_failure`）。
            ($failure:expr $(,)?) => {{
                let terminal_failure = active_failure!(
                    &failure_context,
                    selected,
                    $failure,
                    &mut V3RelayProviderFailurePolicyState {
                        failed_candidates: &mut failed_candidates,
                        trace: &mut trace,
                        last_external_http: &mut last_external_http,
                    },
                    &mut retry_selected,
                    failure_events,
                )
                .await
                .map_err(V3RelayCoreError::Target)?;
                if let Some(failure) = terminal_failure {
                    return Ok(C::assemble_failure_output(
                        failure,
                        trace,
                        std::mem::take(failure_events),
                    ));
                }
                continue;
            }};
            ($stage:expr, $kind:expr, $error:expr $(,)?) => {{
                handle_provider_request_failure!(C::request_failure_builder($stage, $kind, $error))
            }};
        }
        let outbound_graph = match run_v3_relay_request_outbound_graph(
            req06,
            manifest,
            provider_wire_protocol,
            transport_intent,
            request_id,
            &drop_ctx,
            C::EXPECTED_PROVIDER_TYPE,
            provider_header_overrides.clone(),
            &mut trace,
        ) {
            Ok(out) => out,
            // 请求侧 compat 分类（载荷边界违规 / 请求载荷非法 / 其它）由
            // `V3ProviderCompatError` 承载，是协议语义：先由 codec 按自身 typed
            // 分类装配失败；未覆写时才退回通用 request 失败形状（与覆写前一致）。
            // Projection 与 Compat 携带同一 typed 错误、在同一原 owner 判定
            // 598/502，故走同一入口。
            Err(V3RelayRequestGraphError::Projection(error)) => {
                match C::request_compat_failure(error.clone()) {
                    Some(failure) => handle_provider_request_failure!(failure),
                    None => handle_provider_request_failure!(
                        "V3HubReqOutbound07ProviderSemantic",
                        "provider_request_projection_error",
                        error
                    ),
                }
            }
            Err(V3RelayRequestGraphError::Compat(error)) => {
                match C::request_compat_failure(error.clone()) {
                    Some(failure) => handle_provider_request_failure!(failure),
                    None => handle_provider_request_failure!(
                        "ProviderReqCompat06ProviderCompat",
                        "provider_request_compat_error",
                        error
                    ),
                }
            }
            Err(V3RelayRequestGraphError::Wire(error)) => handle_provider_request_failure!(
                "V3ProviderReqOutbound08WirePayload",
                "provider_request_wire_error",
                error
            ),
            Err(V3RelayRequestGraphError::Transport(error)) => handle_provider_request_failure!(
                "V3ProviderReqOutbound09TransportRequest",
                "provider_transport_request_error",
                error
            ),
            Err(V3RelayRequestGraphError::Target(error)) => {
                return Err(V3RelayCoreError::Target(error));
            }
        };
        refill.restore_plan = outbound_graph.restore_plan;
        let namespace_registry = outbound_graph.namespace_registry;
        // 响应侧 hook 需要的 namespace registry 只在出站图之后可得，就地补齐载体。
        if let Some(entry) = refill.entry.as_mut() {
            entry.namespace_registry_for_response_hooks = namespace_registry.clone();
            entry.custom_tool_function_binding = outbound_graph.custom_tool_function_binding;
        }
        let transport_request = outbound_graph.transport_request;
        // 协议入口契约（身份头 / transport intent）只由 codec 声明一次。
        let transport_request = C::apply_entry_request_contract(
            transport_request,
            provider_wire_protocol,
            outbound_graph.upstream_requires_sse,
            transport_intent,
            refill.entry.as_ref(),
        )?;
        let transport_request = match bind_v3_selected_business_auth_kind(
            manifest,
            &selected.candidate,
            provider_wire_protocol,
            transport_request,
        ) {
            Ok(request) => request,
            Err(error) => handle_provider_request_failure!(
                "V3ProviderReqOutbound09TransportRequest",
                "provider_transport_auth_kind_error",
                error
            ),
        };
        let transport_request = if let Some((pipeline_id, port, runtime_generation)) =
            failure_session_scope.transport_handoff_scope()
        {
            let handoff_scope = routecodex_v3_provider_responses::V3ProviderTransportHandoffScope {
                pipeline_id: pipeline_id.to_string(),
                server_id: server_id.to_string(),
                port,
                session_scope: format!(
                    "{}:{}:{}",
                    failure_session_scope.server_id(),
                    failure_session_scope.routing_group(),
                    failure_session_scope.session_id()
                ),
                runtime_generation,
            };
            match transport_request.with_handoff_scope(handoff_scope) {
                Ok(request) => request,
                Err(error) => {
                    return Err(V3RelayCoreError::Target(format!(
                        "provider transport handoff scope: {error}"
                    )))
                }
            }
        } else {
            transport_request
        };
        trace.push("V3ProviderReqOutbound09TransportRequest");
        let provider_request_snapshot =
            crate::attempt_recovery::ProviderRequestEvidence::retain(&transport_request);
        if selected.route.estimated_history_turns.is_some()
            && provider_health.provider_blocked_until_compact(
                &failure_context.failure_session_scope,
                &selected_target_provider_id,
            )
        {
            failed_candidates.exclude_candidate(
                &selected,
                routecodex_v3_target::V3_MAX_CANDIDATE_ATTEMPTS_PER_REQUEST,
            );
            continue;
        }
        if !crate::provider_failure_runtime_policy::prepare_selected_dispatch(
            &selected,
            Some(&retained_expanded),
            active_keys.as_deref(),
            active_episode.as_mut(),
            &request_execution_control,
            &provider_health,
            &failure_session_scope,
            &mut failed_candidates,
            v3_relay_provider_policy_now_epoch_ms().map_err(V3RelayCoreError::Target)?,
            transport.is_offline(),
        )
        .map_err(V3RelayCoreError::Target)?
        {
            continue;
        }
        runtime_timing.start_external_nonfatal(request_id, "relay_transport_send");
        let attempt_timeout = v3_relay_transport_send_timeout(
            manifest,
            &selected_target_provider_id,
            transport_request.stream_intent(),
        );
        let attempt_deadline = tokio::time::Instant::now() + attempt_timeout;
        use crate::provider_failure_runtime_policy::account_rotation;
        let (transport_request, rotation_started) = account_rotation::bind_dispatch(
            transport_request,
            &selected,
            active_keys.as_ref(),
            &request_execution_control,
        );
        let mut transport_result = tokio::time::timeout_at(
            attempt_deadline,
            crate::attempt_recovery::send_with_recovery(
                transport,
                transport_request,
                manifest,
                &selected.candidate,
                &provider_health,
                &failure_session_scope,
                &request_execution_control,
            ),
        )
        .await
        .unwrap_or_else(|_elapsed| {
            // provider 挂起（响应头等待超时）：归一化为 Transport 错误进入错误链
            // （记录 provider failure + reselect 切 provider + 连续失败拉黑），
            // 避免客户端无限重试命中同一挂起 provider。
            Err(V3ProviderError::Transport {
                request_id: request_id.to_string(),
                provider_id: selected_target_provider_id.clone(),
                reason: "provider response header timed out (suspected hang)".to_string(),
            })
        });
        if !account_rotation::observe_dispatch_result(
            &mut transport_result,
            &selected,
            active_keys.as_deref(),
            &request_execution_control,
            rotation_started.as_deref(),
            &mut failed_candidates,
        )
        .map_err(V3RelayCoreError::Target)?
        {
            runtime_timing.finish_external_nonfatal(request_id, "relay_transport_send");
            continue;
        }
        active_attempt_dispatched = account_rotation::dispatch_started(rotation_started.as_deref());
        let transport_attempt = if active_attempt_dispatched {
            last_external_http = None;
            attempt_budget.admit_transport_attempt().map_err(|error| {
                V3RelayCoreError::Target(format!(
                    "V3ExecutionAttemptBudget rejected provider transport attempt: {error}"
                ))
            })?
        } else {
            attempt_budget.transport_attempts()
        };
        if let Err(error) = &transport_result {}
        let provider_raw = match transport_result {
            Ok(raw) => raw,
            Err(V3ProviderError::HttpStatus { response }) => {
                last_external_http = Some(
                    crate::hub_v1::relay_runtime_shared::external_http_witness(&response),
                );
                let mut failure = if response.body_read_failure.is_some() {
                    crate::hub_v1::relay_runtime_shared::provider_http_body_read_failure(
                        &response,
                        &selected_target_provider_id,
                    )
                } else {
                    C::provider_http_failure(
                        response.status,
                        &response.body,
                        &selected_target_provider_id,
                    )
                };
                failure.failed_attempt_evidence = Some(
                    build_v3_runtime_provider_failed_attempt_evidence_from_response(
                        transport_attempt,
                        Some(provider_request_snapshot.value()),
                        response.status,
                        &response.headers,
                        &response.body,
                        response.body_read_failure.as_deref(),
                    ),
                );
                runtime_timing.finish_external_nonfatal(request_id, "relay_transport_error");
                if let Some(failure) = active_failure!(
                    &failure_context,
                    selected,
                    failure,
                    &mut V3RelayProviderFailurePolicyState {
                        failed_candidates: &mut failed_candidates,
                        trace: &mut trace,
                        last_external_http: &mut last_external_http,
                    },
                    &mut retry_selected,
                    failure_events,
                )
                .await
                .map_err(V3RelayCoreError::Target)?
                {
                    return Ok(C::assemble_failure_output(
                        failure,
                        trace,
                        std::mem::take(failure_events),
                    ));
                }
                continue;
            }
            Err(error) => {
                if let Some(witness) =
                    crate::hub_v1::external_http_witness_from_provider_error(&error)
                {
                    last_external_http = Some(witness);
                }
                let failed_attempt_evidence =
                    build_v3_runtime_provider_failed_attempt_evidence_from_error(
                        transport_attempt,
                        Some(provider_request_snapshot.value()),
                        &error,
                    );
                let mut failure =
                    C::provider_transport_failure(error, &selected_target_provider_id);
                failure.failed_attempt_evidence = failed_attempt_evidence;
                runtime_timing.finish_external_nonfatal(request_id, "relay_transport_error");
                if let Some(failure) = active_failure!(
                    &failure_context,
                    selected,
                    failure,
                    &mut V3RelayProviderFailurePolicyState {
                        failed_candidates: &mut failed_candidates,
                        trace: &mut trace,
                        last_external_http: &mut last_external_http,
                    },
                    &mut retry_selected,
                    failure_events,
                )
                .await
                .map_err(V3RelayCoreError::Target)?
                {
                    return Ok(C::assemble_failure_output(
                        failure,
                        trace,
                        std::mem::take(failure_events),
                    ));
                }
                continue;
            }
        };
        // The upstream answered: from this instant its head is real evidence,
        // whatever the body turns out to be. Recorded before the body is
        // interpreted so a stream whose payload never decodes is never reported
        // as if no response had arrived. A branch that can read a body replaces
        // this with the fuller witness.
        last_external_http = Some(crate::hub_v1::external_http_witness_head(&provider_raw));
        runtime_timing.finish_external_nonfatal(request_id, "relay_transport_response");
        let provider_status = provider_raw.status();
        let sse_first_frame_elapsed =
            std::time::Duration::from_millis(provider_raw.sse_first_frame_elapsed_ms());
        match provider_raw.into_body() {
            V3ProviderResponseBody::Json(bytes) => {
                let provider_value: Value = match serde_json::from_slice(&bytes) {
                    Ok(value) => value,
                    Err(error) => {
                        let mut failure = C::provider_transport_failure(
                            V3ProviderError::ResponseBody {
                                request_id: request_id.to_string(),
                                provider_id: selected_target_provider_id.clone(),
                                reason: format!("provider JSON response decode failed: {error}"),
                            },
                            &selected_target_provider_id,
                        );
                        failure.provider_status = Some(provider_status);
                        let terminal_failure = active_failure!(
                            &failure_context,
                            selected,
                            failure.clone(),
                            &mut V3RelayProviderFailurePolicyState {
                                failed_candidates: &mut failed_candidates,
                                trace: &mut trace,
                                last_external_http: &mut last_external_http,
                            },
                            &mut retry_selected,
                            failure_events,
                        )
                        .await
                        .map_err(V3RelayCoreError::Target)?;
                        if let Some(failure) = terminal_failure {
                            return Ok(C::assemble_failure_output(
                                failure,
                                trace,
                                std::mem::take(failure_events),
                            ));
                        }
                        if attempt_budget.residence_deadline() <= std::time::Instant::now() {
                            return Ok(C::assemble_failure_output(
                                terminalize_provider_failure(failure, last_external_http.clone()),
                                trace,
                                std::mem::take(failure_events),
                            ));
                        }
                        continue;
                    }
                };
                let provider_response_snapshot = (crate::attempt_recovery::capture_snapshot_stage(
                    manifest,
                    "provider-response",
                )
                    || crate::attempt_recovery::diagnostics_triggered(&request_execution_control))
                .then(|| provider_value.clone());
                let has_business_content =
                    v3_provider_json_attempt_has_deliverable_business_content(
                        provider_wire_protocol,
                        &provider_value,
                    );
                let projection = if has_business_content {
                    refill.round = None;
                    C::project_json_response(
                        request_id,
                        failure_session_scope.session_id(),
                        provider_value,
                        provider_wire_protocol,
                        &req05.previous.previous.previous.payload.0,
                        if C::BUFFERED_SSE_RESPONSE {
                            transport_intent
                        } else {
                            V3HubTransportIntent::Json
                        },
                        &mut trace,
                        selected_target_compatibility_profile.as_deref(),
                        retain_response_cipher,
                        request_tool_thinking_enabled,
                        &selected_target_model_id,
                        &namespace_registry,
                        refill,
                    )
                } else {
                    Err(V3RelayCoreError::Target(
                        "provider_response_empty".to_string(),
                    ))
                };
                let (client_response, framed_stream, semantic_response) =
                    match projection.and_then(|response| {
                        // 语义状态必须早于客户端帧化读取：SSE 客户端帧化会把语义体
                        // 换成 Null，之后再读只能得到缺失。这里只保留只读快照。
                        let semantic = response.clone();
                        C::frame_buffered_response(response, transport_intent, &attempt_budget)
                            .map(|(response, stream)| (response, stream, semantic))
                    }) {
                        Ok(closeout) => closeout,
                        Err(error @ V3RelayCoreError::ExecutionControlResponse(_)) => {
                            return Err(error);
                        }
                        Err(error) => {
                            let (mut failure, response_processing_code) = if !has_business_content {
                                (
                                    provider_request_failure(
                                        "V3ProviderRespInbound01Raw",
                                        "provider_response_empty",
                                        "provider returned no deliverable business content",
                                    ),
                                    None,
                                )
                            } else {
                                C::json_projection_failure(
                                    error,
                                    request_id,
                                    &selected_target_provider_id,
                                )
                            };
                            failure.provider_status = Some(provider_status);
                            if let Some(failure) = active_failure!(
                                &failure_context,
                                selected,
                                failure,
                                &mut V3RelayProviderFailurePolicyState {
                                    failed_candidates: &mut failed_candidates,
                                    trace: &mut trace,
                                    last_external_http: &mut last_external_http,
                                },
                                &mut retry_selected,
                                failure_events,
                                response_processing_code,
                            )
                            .await
                            .map_err(V3RelayCoreError::Target)?
                            {
                                return Ok(C::assemble_failure_output(
                                    failure,
                                    trace,
                                    std::mem::take(failure_events),
                                ));
                            }
                            continue;
                        }
                    };
                if framed_stream.is_some() {
                    trace.push("V3ServerRespOutbound06ClientFrame");
                }
                let attempt_success_receipt =
                    crate::nodes::V3AttemptSuccessReceipt::from_buffered_terminal_attempt();
                if let (Some(keys), Some(episode)) =
                    (active_keys.as_deref(), active_episode.as_mut())
                {
                    keys.accepted_success(episode)
                        .map_err(|error| V3RelayCoreError::Target(error.to_string()))?;
                }
                let success_now_ms =
                    v3_relay_provider_policy_now_epoch_ms().map_err(V3RelayCoreError::Target)?;
                crate::provider_failure_runtime_policy::record_v3_route_affinity_success(
                    active_keys.as_deref(),
                    &failure_session_scope,
                    &selected,
                    success_now_ms,
                );
                failed_candidates
                    .settle_success(
                        &attempt_success_receipt,
                        &provider_health,
                        &request_execution_control,
                        &failure_session_scope,
                        &selected,
                        success_now_ms,
                    )
                    .map_err(|error| V3RelayCoreError::Target(error.to_string()))?;
                let mut observability = build_v3_relay_observability(
                    C::ENTRY_KIND,
                    &selected,
                    if transport_intent == V3HubTransportIntent::Sse {
                        "sse"
                    } else {
                        "json"
                    },
                );
                observability.provider_status = Some(provider_status);
                // 语义体（帧化前）才是 lifecycle 状态的权威来源：SSE 客户端的
                // 客户端帧化会把语义体换成 Null，之后读取只能得到缺失，会把
                // `incomplete` 之类的真实终态误报成 completed。
                observability.response_status = semantic_response
                    .get("status")
                    .and_then(Value::as_str)
                    .filter(|status| !status.trim().is_empty())
                    .map(str::to_string)
                    .or_else(|| Some("completed".to_string()));
                // Attempt display counts the selected candidate round plus the
                // failures already recorded for this request; it never adds a send.
                observability.attempts =
                    Some(selected.attempts.saturating_add(failure_events.len()));
                observability.finish_reason = read_v3_runtime_finish_reason(&semantic_response);
                observability.usage = extract_v3_runtime_usage_summary(&semantic_response);
                observability.timing =
                    runtime_timing.finish_runtime_nonfatal(request_id, "relay_json_closeout");
                if let Some(pending) = route_policy_pending.as_ref() {
                    if let Err(error) = pending.commit::<String>() {
                        eprintln!(
                            "[route-policy] non-fatal commit warning req={request_id} stage=relay_json_closeout: {error}"
                        );
                    }
                }
                // Keep failed identities for a possible continuation. They are only
                // consumed after the loop marks that continuation as InternalFollowup.
                request_execution_control
                    .store_refill_excluded_candidates(std::mem::take(&mut *failed_candidates))
                    .map_err(|error| V3RelayCoreError::Target(error.to_string()))?;
                observability.provider_failure_events = std::mem::take(failure_events);
                let output = C::assemble_json_output(
                    client_response,
                    trace,
                    observability,
                    V3RelayProviderSnapshots {
                        provider_request: (crate::attempt_recovery::capture_snapshot_stage(
                            manifest,
                            "provider-request",
                        ) || crate::attempt_recovery::diagnostics_triggered(
                            &request_execution_control,
                        ))
                        .then(|| provider_request_snapshot.value()),
                        provider_response: provider_response_snapshot,
                    },
                );
                return Ok(C::finalize_buffered_output(output, framed_stream, None));
            }
            V3ProviderResponseBody::Sse(stream) if C::BUFFERED_SSE_RESPONSE => {
                let sse_idle_timeout =
                    v3_provider_sse_idle_timeout(manifest, &selected_target_provider_id)
                        .map_err(V3RelayCoreError::Target)?;
                let stream = guard_v3_provider_sse_attempt_deadline(
                    request_id,
                    &selected_target_provider_id,
                    stream,
                    attempt_budget.residence_deadline(),
                );
                let stream = guard_v3_provider_sse_idle_with_first_frame_elapsed(
                    request_id,
                    &selected_target_provider_id,
                    stream,
                    sse_idle_timeout,
                    sse_first_frame_elapsed,
                );
                let local_failure = Arc::new(Mutex::new(None));
                let mut stream = guard_v3_relay_sse_payload(
                    request_id,
                    &selected_target_provider_id,
                    stream,
                    &attempt_budget,
                    Arc::clone(&local_failure),
                );
                let mut chunks = Vec::new();
                let mut chunk_error = None;
                while let Some(item) = stream.next().await {
                    match item {
                        Ok(chunk) => chunks.push(chunk.to_vec()),
                        Err(error) => {
                            chunk_error = Some(error);
                            break;
                        }
                    }
                }
                if let Some(error) = local_failure
                    .lock()
                    .unwrap_or_else(|error| error.into_inner())
                    .take()
                {
                    return Err(V3RelayCoreError::ExecutionControlResponse(
                        error.to_string(),
                    ));
                }
                if let Some(error) = chunk_error {
                    // 上游响应头已真实到达：真实状态与内部失败通道分开保留，
                    // 失败形状归协议 codec 原 owner（Responses 保持自己的
                    // 598/599 语义，不用通用预投影改写）。
                    let mut failure =
                        C::provider_transport_failure(error, &selected_target_provider_id);
                    failure.provider_status = Some(provider_status);
                    let terminal_failure = active_failure!(
                        &failure_context,
                        selected,
                        failure.clone(),
                        &mut V3RelayProviderFailurePolicyState {
                            failed_candidates: &mut failed_candidates,
                            trace: &mut trace,
                            last_external_http: &mut last_external_http,
                        },
                        &mut retry_selected,
                        failure_events,
                    )
                    .await
                    .map_err(V3RelayCoreError::Target)?;
                    if let Some(failure) = terminal_failure {
                        return Ok(C::assemble_failure_output(
                            failure,
                            trace,
                            std::mem::take(failure_events),
                        ));
                    }
                    if attempt_budget.residence_deadline() <= std::time::Instant::now() {
                        return Ok(C::assemble_failure_output(
                            terminalize_provider_failure(failure, last_external_http.clone()),
                            trace,
                            std::mem::take(failure_events),
                        ));
                    }
                    continue;
                }
                let provider_response_snapshot = (crate::attempt_recovery::capture_snapshot_stage(
                    manifest,
                    "provider-response",
                )
                    || crate::attempt_recovery::diagnostics_triggered(&request_execution_control))
                .then(|| {
                    serde_json::json!({
                        "object": "routecodex.v3.provider_response_snapshot",
                        "stage": "provider-response",
                        "bodyKind": "sse",
                        "rawSse": chunks
                            .iter()
                            .map(|chunk| String::from_utf8_lossy(chunk).to_string())
                            .collect::<String>(),
                    })
                });
                let attempt_drop_context = drop_ctx
                    .clone()
                    .with_attempt_target(&selected.route.pool_id, &selected_target_provider_id);
                let projected = C::project_buffered_sse_response(
                    request_id,
                    chunks.clone(),
                    provider_wire_protocol,
                    transport_intent,
                    selected_target_compatibility_profile.as_deref(),
                    request_tool_thinking_enabled,
                    &attempt_drop_context,
                    &mut trace,
                    refill,
                )
                .await
                .and_then(|(response, observation)| {
                    // 语义状态必须在客户端帧化之前捕获：SSE 客户端帧化会把语义体
                    // 换成 Null，之后再读只能得到缺失。
                    let semantic = response.clone();
                    C::frame_buffered_response(response, transport_intent, &attempt_budget)
                        .map(|(response, stream)| (response, stream, observation, semantic))
                });
                let (client_response, framed_stream, stream_observation, semantic_response) =
                    match projected {
                        Ok(closeout) => closeout,
                        Err(error @ V3RelayCoreError::ExecutionControlResponse(_)) => {
                            return Err(error);
                        }
                        Err(error) => {
                            let (mut failure, response_processing_code) =
                                C::buffered_sse_closeout_failure(
                                    error,
                                    chunks,
                                    request_id,
                                    &selected_target_provider_id,
                                    provider_wire_protocol,
                                )
                                .await;
                            // 协议 owner 已给出分类时保留其结论：覆盖它会把已判定的
                            // 业务内容失败改写成 provider HTTP 200 witness。仅在
                            // owner 未表态时补上游真实状态。
                            failure.provider_status.get_or_insert(provider_status);
                            if let Some(failure) = active_failure!(
                                &failure_context,
                                selected,
                                failure,
                                &mut V3RelayProviderFailurePolicyState {
                                    failed_candidates: &mut failed_candidates,
                                    trace: &mut trace,
                                    last_external_http: &mut last_external_http,
                                },
                                &mut retry_selected,
                                failure_events,
                                response_processing_code,
                            )
                            .await
                            .map_err(V3RelayCoreError::Target)?
                            {
                                return Ok(C::assemble_failure_output(
                                    failure,
                                    trace,
                                    std::mem::take(failure_events),
                                ));
                            }
                            continue;
                        }
                    };
                if framed_stream.is_some() {
                    trace.push("V3ServerRespOutbound06ClientFrame");
                }
                let attempt_success_receipt =
                    crate::nodes::V3AttemptSuccessReceipt::from_buffered_terminal_attempt();
                if let (Some(keys), Some(episode)) =
                    (active_keys.as_deref(), active_episode.as_mut())
                {
                    keys.accepted_success(episode)
                        .map_err(|error| V3RelayCoreError::Target(error.to_string()))?;
                }
                let success_now_ms =
                    v3_relay_provider_policy_now_epoch_ms().map_err(V3RelayCoreError::Target)?;
                crate::provider_failure_runtime_policy::record_v3_route_affinity_success(
                    active_keys.as_deref(),
                    &failure_session_scope,
                    &selected,
                    success_now_ms,
                );
                failed_candidates
                    .settle_success(
                        &attempt_success_receipt,
                        &provider_health,
                        &request_execution_control,
                        &failure_session_scope,
                        &selected,
                        success_now_ms,
                    )
                    .map_err(|error| V3RelayCoreError::Target(error.to_string()))?;
                let mut observability = build_v3_relay_observability(
                    C::ENTRY_KIND,
                    &selected,
                    if transport_intent == V3HubTransportIntent::Sse {
                        "sse"
                    } else {
                        "json"
                    },
                );
                observability.provider_status = Some(provider_status);
                // Attempt display counts the selected candidate round plus the
                // failures already recorded for this request; it never adds a send.
                observability.attempts =
                    Some(selected.attempts.saturating_add(failure_events.len()));
                // A buffered provider SSE closeout may report usage only in the
                // typed observation (for example cached tokens without any
                // provider finish reason). The client body stays authoritative;
                // the side-channel is only a fallback, and absence stays absence.
                let observation_snapshot = stream_observation.snapshot().ok();
                // The finalized Hub semantics own the lifecycle status; the client
                // frame carries none, so read the pre-framing semantic body first
                // and use the typed observation only as a fallback.
                observability.response_status = semantic_response
                    .get("status")
                    .and_then(Value::as_str)
                    .filter(|status| !status.trim().is_empty())
                    .map(str::to_string)
                    .or_else(|| {
                        observation_snapshot
                            .as_ref()
                            .and_then(|snapshot| snapshot.response_status.clone())
                    })
                    .or_else(|| Some("completed".to_string()));
                observability.finish_reason = read_v3_runtime_finish_reason(&semantic_response)
                    .or_else(|| {
                        observation_snapshot
                            .as_ref()
                            .and_then(|snapshot| snapshot.finish_reason.clone())
                    });
                observability.usage = extract_v3_runtime_usage_summary(&semantic_response)
                    .or_else(|| observation_snapshot.and_then(|snapshot| snapshot.usage));
                observability.timing =
                    runtime_timing.finish_runtime_nonfatal(request_id, "relay_json_closeout");
                // The closeout observation is the SSE client's typed side-channel,
                // so its terminal timing must match the published observability.
                if let Some(timing) = observability.timing {
                    if let Err(error) = stream_observation.record_timing(timing) {
                        eprintln!(
                            "[runtime-timing] non-fatal stream_observation warning req={request_id}: {error}"
                        );
                    }
                }
                if let Some(pending) = route_policy_pending.as_ref() {
                    if let Err(error) = pending.commit::<String>() {
                        eprintln!(
                            "[route-policy] non-fatal commit warning req={request_id} stage=relay_json_closeout: {error}"
                        );
                    }
                }
                // Keep failed identities for a possible continuation. They are only
                // consumed after the loop marks that continuation as InternalFollowup.
                request_execution_control
                    .store_refill_excluded_candidates(std::mem::take(&mut *failed_candidates))
                    .map_err(|error| V3RelayCoreError::Target(error.to_string()))?;
                observability.provider_failure_events = std::mem::take(failure_events);
                let output = C::assemble_json_output(
                    client_response,
                    trace,
                    observability,
                    V3RelayProviderSnapshots {
                        provider_request: (crate::attempt_recovery::capture_snapshot_stage(
                            manifest,
                            "provider-request",
                        ) || crate::attempt_recovery::diagnostics_triggered(
                            &request_execution_control,
                        ))
                        .then(|| provider_request_snapshot.value()),
                        provider_response: provider_response_snapshot,
                    },
                );
                // Only a client SSE projection owns the closeout observation; a
                // JSON client must not leave a server-side SSE finalizer pending.
                return Ok(C::finalize_buffered_output(
                    output,
                    framed_stream,
                    (transport_intent == V3HubTransportIntent::Sse).then_some(stream_observation),
                ));
            }
            V3ProviderResponseBody::Sse(stream) => {
                // 首帧守卫：provider SSE 首帧错误/空流/挂起在响应头前被捕获，
                // 走 provider 失败策略切 provider（客户端无感，对话不断流）。
                let sse_first_frame_timeout_ms = manifest
                    .providers
                    .get(&selected_target_provider_id)
                    .and_then(|provider| provider.sse_first_frame_timeout_ms);
                let stream = guard_v3_provider_sse_attempt_deadline(
                    request_id,
                    &selected_target_provider_id,
                    stream,
                    attempt_budget.residence_deadline(),
                );
                let first_frame_result = match tokio::time::timeout_at(
                    attempt_deadline,
                    guard_relay_sse_first_frame_with_elapsed(
                        request_id,
                        &selected_target_provider_id,
                        provider_wire_protocol,
                        stream,
                        sse_first_frame_timeout_ms,
                        sse_first_frame_elapsed,
                        C::ENTRY_PROTOCOL == V3HubEntryProtocol::OpenAiChat,
                    ),
                )
                .await
                {
                    Err(_) => Err(V3ProviderError::Transport {
                        request_id: request_id.to_string(),
                        provider_id: selected_target_provider_id.clone(),
                        reason: format!(
                            "provider SSE stream exceeded the configured request timeout ({}ms) before first frame",
                            attempt_timeout.as_millis()
                        ),
                    }),
                    Ok(stream) => stream,
                };
                let guarded_stream = match first_frame_result {
                    Ok(stream) => stream,
                    Err(error @ V3ProviderError::ClientDisconnect { .. }) => {
                        // The client owns this lifecycle termination. Do not feed it
                        // into provider Error01-05, health, retry, or reselect.
                        let failure = provider_runtime_failure(error, &selected_target_provider_id);
                        return Ok(C::assemble_failure_output(
                            failure,
                            trace,
                            std::mem::take(failure_events),
                        ));
                    }
                    Err(error) => {
                        let residence_deadline_error = matches!(
                            &error,
                            V3ProviderError::Transport { reason, .. }
                                if reason.contains("provider SSE attempt exceeded the request residence deadline")
                        );
                        let mut failure =
                            provider_runtime_failure(error, &selected_target_provider_id);
                        failure.provider_status = Some(provider_status);
                        let terminal_failure = active_failure!(
                            &failure_context,
                            selected,
                            failure.clone(),
                            &mut V3RelayProviderFailurePolicyState {
                                failed_candidates: &mut failed_candidates,
                                trace: &mut trace,
                                last_external_http: &mut last_external_http,
                            },
                            &mut retry_selected,
                            failure_events,
                        )
                        .await
                        .map_err(V3RelayCoreError::Target)?;
                        if let Some(failure) = terminal_failure {
                            return Ok(C::assemble_failure_output(
                                failure,
                                trace,
                                std::mem::take(failure_events),
                            ));
                        }
                        if residence_deadline_error
                            || attempt_budget.residence_deadline() <= std::time::Instant::now()
                        {
                            return Ok(C::assemble_failure_output(
                                terminalize_provider_failure(failure, last_external_http.clone()),
                                trace,
                                std::mem::take(failure_events),
                            ));
                        }
                        continue;
                    }
                };
                // 首帧已收：后续流仍受 idle guard 约束（provider 发一帧后挂起
                // provider 配置窗口 → 归一化为 Transport 错误进入错误链，客户端不无限等待）。
                let idle_guarded_stream = guard_v3_provider_sse_idle(
                    request_id,
                    &selected_target_provider_id,
                    guarded_stream,
                    v3_provider_sse_idle_timeout(manifest, &selected_target_provider_id)
                        .map_err(V3RelayCoreError::Target)?,
                );
                let stream_observation = V3RuntimeStreamObservation::default()
                    .with_projection_drop_context(drop_ctx.clone().with_attempt_target(
                        &selected.route.pool_id,
                        &selected_target_provider_id,
                    ));
                let idle_guarded_stream = observe_v3_provider_sse(
                    idle_guarded_stream,
                    stream_observation.clone(),
                    provider_wire_protocol,
                    request_id.to_string(),
                    selected_target_provider_id.clone(),
                );
                if transport_intent == V3HubTransportIntent::Json {
                    let local_failure = Arc::new(Mutex::new(None));
                    let stream = guard_v3_relay_sse_payload(
                        request_id,
                        &selected_target_provider_id,
                        idle_guarded_stream,
                        &attempt_budget,
                        Arc::clone(&local_failure),
                    );
                    let materialized =
                        super::responses_relay_runtime::materialize_v3_provider_sse_as_canonical_response_with_observation(
                            C::ENTRY_PROTOCOL,
                            provider_wire_protocol,
                            stream,
                            &stream_observation,
                        ).await;
                    if let Some(error) = local_failure
                        .lock()
                        .unwrap_or_else(|error| error.into_inner())
                        .take()
                    {
                        return Err(V3RelayCoreError::Target(format!(
                            "V3ExecutionAttemptPayloadStore relay local resource failure: {error}"
                        )));
                    }
                    let provider_value = match materialized {
                        Ok(value) => Ok(value),
                        Err(error) => Err(match error {
                            super::responses_relay_runtime::V3ResponsesRelayRuntimeError::ProviderResponseEmpty { .. } =>
                                provider_request_failure("V3ProviderRespInbound01Raw", "provider_response_empty",
                                    "provider returned no deliverable business content"),
                            other => provider_runtime_failure(V3ProviderError::ResponseBody {
                                request_id: request_id.to_string(), provider_id: selected_target_provider_id.clone(),
                                reason: other.to_string(),
                            }, &selected_target_provider_id),
                        }),
                    };
                    let projection = match provider_value {
                        Ok(value) => {
                            let snapshot = (crate::attempt_recovery::capture_snapshot_stage(
                                manifest,
                                "provider-response",
                            ) || crate::attempt_recovery::diagnostics_triggered(
                                &request_execution_control,
                            ))
                            .then(|| value.clone());
                            refill.round = None;
                            match C::project_json_response(
                                request_id,
                                failure_session_scope.session_id(),
                                value,
                                provider_wire_protocol,
                                &req05.previous.previous.previous.payload.0,
                                V3HubTransportIntent::Sse,
                                &mut trace,
                                selected_target_compatibility_profile.as_deref(),
                                retain_response_cipher,
                                request_tool_thinking_enabled,
                                &selected_target_model_id,
                                &namespace_registry,
                                refill,
                            ) {
                                Ok(client) => Ok((client, snapshot)),
                                Err(error) => Err(provider_response_governance_failure(
                                    error,
                                    request_id,
                                    &selected_target_provider_id,
                                )),
                            }
                        }
                        Err(failure) => Err((failure, None)),
                    };
                    let (client_response, provider_response_snapshot) = match projection {
                        Ok(projected) => projected,
                        Err((mut failure, response_processing_code)) => {
                            failure.provider_status = Some(provider_status);
                            if let Some(failure) = active_failure!(
                                &failure_context,
                                selected,
                                failure,
                                &mut V3RelayProviderFailurePolicyState {
                                    failed_candidates: &mut failed_candidates,
                                    trace: &mut trace,
                                    last_external_http: &mut last_external_http,
                                },
                                &mut retry_selected,
                                failure_events,
                                response_processing_code,
                            )
                            .await
                            .map_err(V3RelayCoreError::Target)?
                            {
                                return Ok(C::assemble_failure_output(
                                    failure,
                                    trace,
                                    std::mem::take(failure_events),
                                ));
                            }
                            continue;
                        }
                    };
                    let receipt =
                        crate::nodes::V3AttemptSuccessReceipt::from_buffered_terminal_attempt();
                    if let (Some(keys), Some(episode)) =
                        (active_keys.as_deref(), active_episode.as_mut())
                    {
                        keys.accepted_success(episode)
                            .map_err(|error| V3RelayCoreError::Target(error.to_string()))?;
                    }
                    let success_now_ms = v3_relay_provider_policy_now_epoch_ms()
                        .map_err(V3RelayCoreError::Target)?;
                    crate::provider_failure_runtime_policy::record_v3_route_affinity_success(
                        active_keys.as_deref(),
                        &failure_session_scope,
                        &selected,
                        success_now_ms,
                    );
                    failed_candidates
                        .settle_success(
                            &receipt,
                            &provider_health,
                            &request_execution_control,
                            &failure_session_scope,
                            &selected,
                            success_now_ms,
                        )
                        .map_err(|error| V3RelayCoreError::Target(error.to_string()))?;
                    let mut observability =
                        build_v3_relay_observability(C::ENTRY_KIND, &selected, "json");
                    observability.provider_status = Some(provider_status);
                    observability.response_status = Some("completed".to_string());
                    observability.finish_reason = read_v3_runtime_finish_reason(&client_response);
                    observability.usage = extract_v3_runtime_usage_summary(&client_response);
                    observability.timing = runtime_timing
                        .finish_runtime_nonfatal(request_id, "relay_sse_to_json_closeout");
                    if let Some(pending) = route_policy_pending.as_ref() {
                        if let Err(error) = pending.commit::<String>() {
                            eprintln!(
                                "[route-policy] non-fatal commit warning req={request_id} stage=relay_sse_to_json_closeout: {error}"
                            );
                        }
                    }
                    observability.provider_failure_events = std::mem::take(failure_events);
                    return Ok(C::assemble_json_output(
                        client_response,
                        trace,
                        observability,
                        V3RelayProviderSnapshots {
                            provider_request: (crate::attempt_recovery::capture_snapshot_stage(
                                manifest,
                                "provider-request",
                            ) || crate::attempt_recovery::diagnostics_triggered(
                                &request_execution_control,
                            ))
                            .then(|| provider_request_snapshot.value()),
                            provider_response: provider_response_snapshot,
                        },
                    ));
                }
                let projected_sse = match C::project_sse(
                    request_id,
                    idle_guarded_stream,
                    provider_wire_protocol,
                    selected_target_compatibility_profile,
                    retain_response_cipher,
                    request_tool_thinking_enabled,
                    stream_observation.clone(),
                    client_include_usage,
                    C::build_sse_outcome(
                        &provider_health,
                        &failure_session_scope,
                        selected_target_provider_id.clone(),
                        selected_target_interface_id.clone(),
                        selected_target_auth_alias.clone(),
                        selected_target_model_id.clone(),
                        true,
                    ),
                ) {
                    Ok(sse) => sse,
                    Err(error) => {
                        let mut failure = provider_runtime_failure(
                            V3ProviderError::ResponseBody {
                                request_id: request_id.to_string(),
                                provider_id: selected_target_provider_id.clone(),
                                reason: format!(
                                    "provider response event codec initialization failed: {error}"
                                ),
                            },
                            &selected_target_provider_id,
                        );
                        failure.provider_status = Some(provider_status);
                        if let Some(failure) = active_failure!(
                            &failure_context,
                            selected,
                            failure,
                            &mut V3RelayProviderFailurePolicyState {
                                failed_candidates: &mut failed_candidates,
                                trace: &mut trace,
                                last_external_http: &mut last_external_http,
                            },
                            &mut retry_selected,
                            failure_events,
                        )
                        .await
                        .map_err(V3RelayCoreError::Target)?
                        {
                            return Ok(C::assemble_failure_output(
                                failure,
                                trace,
                                std::mem::take(failure_events),
                            ));
                        }
                        continue;
                    }
                };
                let projected_sse = wrap_v3_relay_client_sse_usage_observation(
                    projected_sse,
                    C::ENTRY_PROTOCOL,
                    stream_observation.clone(),
                );

                // Broker arbitration owns the complete provider attempt.  No
                // projected byte crosses into the Front until the codec has
                // reached a successful terminal EOF.  A failure after any
                // number of frames discards the entire attempt and enters the
                // same Error01 -> Error05 policy path as pre-first-frame
                // transport failures.
                let mut committed_attempt = V3CommittedClientSseBuilder::with_budget(
                    attempt_budget.clone(),
                )
                .map_err(|error| {
                    V3RelayCoreError::Target(format!(
                        "V3ExecutionAttemptPayloadStore rejected relay attempt: {error}"
                    ))
                })?;
                let mut projected_sse = projected_sse;
                let mut stream_failure = loop {
                    match projected_sse.next().await {
                        Some(Ok(frame)) => {
                            if let Err(error) = committed_attempt.push(frame) {
                                break Some(V3RelayAttemptCollectFailure::LocalStore(error));
                            }
                            match stream_observation.has_semantic_terminal() {
                                Ok(true) => {
                                    if let Err(error) =
                                        committed_attempt.mark_last_frame_as_terminal()
                                    {
                                        break Some(V3RelayAttemptCollectFailure::LocalStore(
                                            error,
                                        ));
                                    }
                                }
                                Ok(false) => {}
                                Err(reason) => {
                                    break Some(V3RelayAttemptCollectFailure::Observation(reason))
                                }
                            }
                        }
                        Some(Err(reason)) => {
                            match stream_observation.take_client_disconnect() {
                                Ok(true) => {
                                    break Some(V3RelayAttemptCollectFailure::ClientDisconnect)
                                }
                                Ok(false) => {}
                                Err(error) => {
                                    break Some(V3RelayAttemptCollectFailure::Observation(error))
                                }
                            }
                            if let Some(error) = stream_observation
                                .take_response_governance_failure()
                                .map_err(V3RelayCoreError::Target)?
                            {
                                break Some(V3RelayAttemptCollectFailure::ResponseGovernance(
                                    error,
                                ));
                            }
                            // Governance interception is a control-plane decision,
                            // not a provider body failure; keep it on its own lane.
                            if reason.starts_with("ROUTECODEX_GOVERNANCE_REJECTED") {
                                break Some(V3RelayAttemptCollectFailure::ProviderResponseBody(
                                    reason,
                                ));
                            }
                            // A projected stream that yielded partial business
                            // content and then failed before its semantic terminal
                            // is a truncated provider body, not a local codec
                            // failure. Keep the provider-transport class so the
                            // exact identity receives its declared health effect;
                            // local governance and client-disconnect lanes stay
                            // on the response-body lane above.
                            let truncated_body = match (
                                stream_observation.has_provider_business_content(),
                                stream_observation.has_semantic_terminal(),
                            ) {
                                (Ok(true), Ok(false)) => true,
                                (Ok(_), Ok(_)) => false,
                                (Err(error), _) | (_, Err(error)) => {
                                    break Some(V3RelayAttemptCollectFailure::Observation(error))
                                }
                            };
                            break Some(if truncated_body {
                                V3RelayAttemptCollectFailure::ProviderTransport(reason)
                            } else {
                                V3RelayAttemptCollectFailure::ProviderResponseBody(reason)
                            });
                        }
                        None => {
                            break match stream_observation.has_provider_business_content() {
                                Ok(true) => {
                                    match stream_observation.has_semantic_terminal() {
                                        Ok(true) => None,
                                        // A truncated HTTP 200 stream that delivered
                                        // partial content but never reached a semantic
                                        // terminal is a provider transport failure, not
                                        // a local payload-store error. It must enter the
                                        // provider failure policy so the exact identity
                                        // is cooled and a candidate can be reselected.
                                        Ok(false) => {
                                            Some(V3RelayAttemptCollectFailure::ProviderTransport(
                                                "provider SSE stream ended before a semantic terminal"
                                                    .to_string(),
                                            ))
                                        }
                                        Err(error) => {
                                            Some(V3RelayAttemptCollectFailure::Observation(error))
                                        }
                                    }
                                }
                                Ok(false) => {
                                    Some(V3RelayAttemptCollectFailure::ResponseGovernance(
                                        V3HubRelayResponseError::GovernedAttemptEmpty,
                                    ))
                                }
                                Err(error) => {
                                    Some(V3RelayAttemptCollectFailure::Observation(error))
                                }
                            };
                        }
                    }
                };
                if stream_failure.is_none() && C::ENTRY_PROTOCOL == V3HubEntryProtocol::OpenAiChat {
                    if let Err(error) = compile_v3_hub_relay_response_hooks()
                        .govern_complete_chat_sse(&mut committed_attempt, &namespace_registry)
                    {
                        stream_failure = Some(match error {
                            V3RelayCompleteResponseError::Governance(error) => {
                                V3RelayAttemptCollectFailure::ResponseGovernance(error)
                            }
                            V3RelayCompleteResponseError::Processing(reason) => {
                                V3RelayAttemptCollectFailure::ResponseGovernance(
                                    V3HubRelayResponseError::ProviderCompatFailed { reason },
                                )
                            }
                            V3RelayCompleteResponseError::Store(error) => {
                                V3RelayAttemptCollectFailure::LocalStore(error)
                            }
                        });
                    }
                }
                let protocol = match C::ENTRY_PROTOCOL {
                    V3HubEntryProtocol::OpenAiChat => V3HubProviderWireProtocol::OpenAiChat,
                    V3HubEntryProtocol::Responses => V3HubProviderWireProtocol::Responses,
                    V3HubEntryProtocol::Anthropic => V3HubProviderWireProtocol::Anthropic,
                    V3HubEntryProtocol::Gemini => V3HubProviderWireProtocol::Gemini,
                };
                let framed = match stream_failure {
                    Some(failure) => Err(failure),
                    None => frame_projected_sse_attempt(protocol, committed_attempt),
                };
                let committed_sse = match framed {
                    Ok(stream) => stream,
                    Err(failure) => {
                        if matches!(&failure, V3RelayAttemptCollectFailure::ClientDisconnect) {
                            let failure = provider_runtime_failure(
                                V3ProviderError::ClientDisconnect {
                                    request_id: request_id.to_string(),
                                    provider_id: selected_target_provider_id.clone(),
                                },
                                &selected_target_provider_id,
                            );
                            return Ok(C::assemble_failure_output(
                                failure,
                                trace,
                                std::mem::take(failure_events),
                            ));
                        }
                        let (mut failure, response_processing_code) = match failure {
                            V3RelayAttemptCollectFailure::ResponseGovernance(error) => {
                                provider_response_governance_failure(
                                    V3RelayCoreError::ResponseGovernance(error),
                                    request_id,
                                    &selected_target_provider_id,
                                )
                            }
                            V3RelayAttemptCollectFailure::LocalStore(error) => {
                                return Err(V3RelayCoreError::Target(format!(
                                    "V3ExecutionAttemptPayloadStore relay local resource failure: {error}"
                                )));
                            }
                            V3RelayAttemptCollectFailure::Observation(error) => {
                                return Err(V3RelayCoreError::Target(format!(
                                    "V3RuntimeStreamObservation relay control failure: {error}"
                                )));
                            }
                            V3RelayAttemptCollectFailure::ProviderResponseBody(reason) => (
                                provider_runtime_failure(
                                    V3ProviderError::ResponseBody {
                                        request_id: request_id.to_string(),
                                        provider_id: selected_target_provider_id.clone(),
                                        reason: format!(
                                            "provider response event codec failed: {reason}"
                                        ),
                                    },
                                    &selected_target_provider_id,
                                ),
                                None,
                            ),
                            V3RelayAttemptCollectFailure::ProviderTransport(reason) => (
                                provider_runtime_failure(
                                    V3ProviderError::Transport {
                                        request_id: request_id.to_string(),
                                        provider_id: selected_target_provider_id.clone(),
                                        reason,
                                    },
                                    &selected_target_provider_id,
                                ),
                                None,
                            ),
                            V3RelayAttemptCollectFailure::ClientDisconnect => unreachable!(
                                "client disconnect must be returned before provider failure policy"
                            ),
                        };
                        failure.provider_status = Some(provider_status);
                        let terminal_failure = active_failure!(
                            &failure_context,
                            selected,
                            failure.clone(),
                            &mut V3RelayProviderFailurePolicyState {
                                failed_candidates: &mut failed_candidates,
                                trace: &mut trace,
                                last_external_http: &mut last_external_http,
                            },
                            &mut retry_selected,
                            failure_events,
                            response_processing_code,
                        )
                        .await
                        .map_err(V3RelayCoreError::Target)?;
                        if let Some(failure) = terminal_failure {
                            return Ok(C::assemble_failure_output(
                                failure,
                                trace,
                                std::mem::take(failure_events),
                            ));
                        }
                        let deadline_expired =
                            attempt_budget.residence_deadline() <= std::time::Instant::now();
                        if deadline_expired {
                            return Ok(C::assemble_failure_output(
                                terminalize_provider_failure(failure, last_external_http.clone()),
                                trace,
                                std::mem::take(failure_events),
                            ));
                        }
                        continue;
                    }
                };
                let attempt_success_receipt =
                    crate::nodes::V3AttemptSuccessReceipt::from_sealed_sse_attempt(&committed_sse);
                if let (Some(keys), Some(episode)) =
                    (active_keys.as_deref(), active_episode.as_mut())
                {
                    keys.accepted_success(episode)
                        .map_err(|error| V3RelayCoreError::Target(error.to_string()))?;
                }
                let success_now_ms =
                    v3_relay_provider_policy_now_epoch_ms().map_err(V3RelayCoreError::Target)?;
                crate::provider_failure_runtime_policy::record_v3_route_affinity_success(
                    active_keys.as_deref(),
                    &failure_session_scope,
                    &selected,
                    success_now_ms,
                );
                failed_candidates
                    .settle_success(
                        &attempt_success_receipt,
                        &provider_health,
                        &request_execution_control,
                        &failure_session_scope,
                        &selected,
                        success_now_ms,
                    )
                    .map_err(|error| V3RelayCoreError::Target(error.to_string()))?;
                let mut observability =
                    build_v3_relay_observability(C::ENTRY_KIND, &selected, "sse");
                observability.provider_status = Some(provider_status);
                observability.response_status = Some("completed".to_string());
                observability.usage = stream_observation
                    .snapshot()
                    .ok()
                    .and_then(|snapshot| snapshot.usage);
                observability.timing =
                    runtime_timing.finish_runtime_nonfatal(request_id, "relay_json_closeout");
                if let Some(pending) = route_policy_pending.as_ref() {
                    if let Err(error) = pending.commit::<String>() {
                        eprintln!(
                            "[route-policy] non-fatal commit warning req={request_id} stage=relay_json_closeout: {error}"
                        );
                    }
                }
                observability.provider_failure_events = std::mem::take(failure_events);
                // The response chain is recorded only once this attempt is
                // validated and committed. A discarded attempt must not claim
                // the client frame before the reselection trace.
                push_sse_response_chain_trace(&mut trace);
                return Ok(C::assemble_sse_output(
                    committed_sse,
                    trace,
                    observability,
                    stream_observation,
                    V3RelayProviderSnapshots {
                        provider_request: (crate::attempt_recovery::capture_snapshot_stage(
                            manifest,
                            "provider-request",
                        ) || crate::attempt_recovery::diagnostics_triggered(
                            &request_execution_control,
                        ))
                        .then(|| provider_request_snapshot.value()),
                        provider_response: None,
                    },
                ));
            }
        }
    }
}

/// 带 Chat Process 有界续杯的 relay 执行入口（骨架之上的唯一循环）。
///
/// 续杯策略仍只有一处实现（`decide_v3_chat_process_refill`）。本函数只负责：
/// - 为一个客户端请求创建并复用同一份执行控制，连续续杯额度不按执行重置、
///   也不跨请求共享；
/// - 每次执行后读取骨架发布的 round，并据共享策略决定是否再执行一次；
/// - 把前几轮业务项与 usage 累积到载体，供 codec 在投影前合并；
/// - 失败事件跨轮累积，中间轮不产生任何客户端交付。
#[allow(clippy::too_many_arguments)]
pub(crate) async fn execute_v3_relay_runtime_with_chat_process_refill<C, T>(
    manifest: &V3Config05ManifestPublished,
    server_id: &str,
    failure_session_scope: V3ProviderFailureSessionScope,
    request_id: &str,
    endpoint_path: &str,
    execution_mode: V3HubExecutionMode,
    initial_payload: Value,
    transport: &T,
    provider_health: V3ProviderFailureRuntimeHealth,
    initial_handoff: Option<crate::V3ResponsesProtocolRelayHandoff>,
    active_keys: Option<Arc<routecodex_v3_target::V3ActiveKeySelectionState>>,
) -> Result<
    (C::Output, Vec<V3RuntimeProviderFailureObservation>),
    (V3RelayCoreError, Vec<V3RuntimeProviderFailureObservation>),
>
where
    C: V3RelayProtocolCodec,
    T: ResponsesTransport,
{
    execute_v3_relay_runtime_with_chat_process_refill_and_options::<C, T>(
        manifest,
        server_id,
        failure_session_scope,
        request_id,
        endpoint_path,
        execution_mode,
        initial_payload,
        transport,
        provider_health,
        Vec::new(),
        true,
        initial_handoff,
        active_keys,
    )
    .await
}

/// 带入口载体的续杯入口：协议入口把自己的 seed 事实（身份头、请求用途、路由
/// 策略、图像历史）一次性交给骨架，骨架只搬运。既有入口保持原签名不变。
/// `refill_enabled`：该入口在基线上是否参与 Chat Process 续杯。只有真正含续杯
/// 循环的入口传 true；单次执行入口必须传 false，否则会多发一次 Provider 请求。
#[allow(clippy::too_many_arguments)]
pub(crate) async fn execute_v3_relay_runtime_with_chat_process_refill_and_entry<C, T>(
    manifest: &V3Config05ManifestPublished,
    server_id: &str,
    failure_session_scope: V3ProviderFailureSessionScope,
    request_id: &str,
    endpoint_path: &str,
    execution_mode: V3HubExecutionMode,
    initial_payload: Value,
    transport: &T,
    provider_health: V3ProviderFailureRuntimeHealth,
    provider_header_overrides: Vec<V3ProviderRequestHeader>,
    allow_exhaustion_rescue_probe: bool,
    initial_handoff: Option<crate::V3ResponsesProtocolRelayHandoff>,
    active_keys: Option<Arc<routecodex_v3_target::V3ActiveKeySelectionState>>,
    entry: Option<V3RelayProtocolEntry>,
    refill_enabled: bool,
    refill_prefix: crate::kernel::V3ResponsesRefillPrefix,
    initial_failures: std::collections::BTreeMap<String, u8>,
) -> Result<
    (C::Output, Vec<V3RuntimeProviderFailureObservation>),
    (
        V3RelayCoreError,
        Vec<V3RuntimeProviderFailureObservation>,
        bool,
    ),
>
where
    C: V3RelayProtocolCodec,
    T: ResponsesTransport,
{
    execute_v3_relay_runtime_refill_loop::<C, T>(
        manifest,
        server_id,
        failure_session_scope,
        request_id,
        endpoint_path,
        execution_mode,
        initial_payload,
        transport,
        provider_health,
        provider_header_overrides,
        allow_exhaustion_rescue_probe,
        initial_handoff,
        active_keys,
        entry,
        refill_enabled,
        refill_prefix,
        initial_failures,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn execute_v3_relay_runtime_with_chat_process_refill_and_options<C, T>(
    manifest: &V3Config05ManifestPublished,
    server_id: &str,
    failure_session_scope: V3ProviderFailureSessionScope,
    request_id: &str,
    endpoint_path: &str,
    execution_mode: V3HubExecutionMode,
    initial_payload: Value,
    transport: &T,
    provider_health: V3ProviderFailureRuntimeHealth,
    provider_header_overrides: Vec<V3ProviderRequestHeader>,
    allow_exhaustion_rescue_probe: bool,
    initial_handoff: Option<crate::V3ResponsesProtocolRelayHandoff>,
    active_keys: Option<Arc<routecodex_v3_target::V3ActiveKeySelectionState>>,
) -> Result<
    (C::Output, Vec<V3RuntimeProviderFailureObservation>),
    (V3RelayCoreError, Vec<V3RuntimeProviderFailureObservation>),
>
where
    C: V3RelayProtocolCodec,
    T: ResponsesTransport,
{
    execute_v3_relay_runtime_refill_loop::<C, T>(
        manifest,
        server_id,
        failure_session_scope,
        request_id,
        endpoint_path,
        execution_mode,
        initial_payload,
        transport,
        provider_health,
        provider_header_overrides,
        allow_exhaustion_rescue_probe,
        initial_handoff,
        active_keys,
        None,
        true,
        Default::default(),
        Default::default(),
    )
    .await
    .map_err(|(error, events, _)| (error, events))
}

#[allow(clippy::too_many_arguments)]
async fn execute_v3_relay_runtime_refill_loop<C, T>(
    manifest: &V3Config05ManifestPublished,
    server_id: &str,
    failure_session_scope: V3ProviderFailureSessionScope,
    request_id: &str,
    endpoint_path: &str,
    execution_mode: V3HubExecutionMode,
    initial_payload: Value,
    transport: &T,
    provider_health: V3ProviderFailureRuntimeHealth,
    provider_header_overrides: Vec<V3ProviderRequestHeader>,
    allow_exhaustion_rescue_probe: bool,
    initial_handoff: Option<crate::V3ResponsesProtocolRelayHandoff>,
    active_keys: Option<Arc<routecodex_v3_target::V3ActiveKeySelectionState>>,
    entry: Option<V3RelayProtocolEntry>,
    refill_enabled: bool,
    refill_prefix: crate::kernel::V3ResponsesRefillPrefix,
    initial_failures: std::collections::BTreeMap<String, u8>,
) -> Result<
    (C::Output, Vec<V3RuntimeProviderFailureObservation>),
    (
        V3RelayCoreError,
        Vec<V3RuntimeProviderFailureObservation>,
        bool,
    ),
>
where
    C: V3RelayProtocolCodec,
    T: ResponsesTransport,
{
    let request_execution_control = super::relay_runtime_shared::relay_request_execution_control(
        manifest,
        server_id,
        initial_handoff.as_ref(),
        entry
            .as_ref()
            .and_then(|entry| entry.request_execution_control.as_ref()),
    )
    .map_err(|error| (error, Vec::new(), false))?;
    let max_refills =
        super::resp_chat_process_03_governed::v3_chat_process_refill_max_consecutive();
    let mut payload = initial_payload;
    let mut initial_handoff = initial_handoff;
    // Direct 阶段交给 Relay 的 handoff 已经记录了同一次请求的前序失败尝试证据。
    // 它必须作为 Relay 首次执行的起点，否则客户端失败证据只保留 Relay 阶段，
    // 丢掉同协议 Direct 的真实失败。
    let mut failure_events: Vec<V3RuntimeProviderFailureObservation> = initial_handoff
        .as_mut()
        .map(|handoff| std::mem::take(&mut handoff.provider_failure_events))
        .unwrap_or_default();
    // Direct 阶段已接受的轮次随 handoff 一起到达：它们必须作为本次 Relay 的
    // 起点，否则最终交付只剩 Relay 自己的轮次。
    let prefix = match initial_handoff.as_mut() {
        Some(handoff) => std::mem::take(&mut handoff.refill_prefix),
        None => refill_prefix,
    };
    let mut carrier = V3RelayRefillCarrier {
        request_origin_kind: entry
            .as_ref()
            .and_then(|entry| entry.request_origin_kind)
            .unwrap_or(crate::operation_runner::V3RequestOriginKind::ClientEntry),
        restore_plan: None,
        active_keys: initial_handoff
            .as_ref()
            .and_then(|handoff| handoff.active_keys.clone())
            .or(active_keys),
        request_execution_control,
        accumulated_items: prefix.items,
        accumulated_usage: prefix.usage,
        accumulated_trace: Vec::new(),
        accumulated_failures: Vec::new(),
        accumulated_attempts: None,
        initial_failures: (!initial_failures.is_empty()).then_some(initial_failures),
        round: None,
        entry: entry.clone(),
    };
    loop {
        carrier.round = None;
        let mut output = Box::pin(execute_v3_relay_runtime_core::<C, T>(
            manifest,
            server_id,
            failure_session_scope.clone(),
            request_id,
            endpoint_path,
            execution_mode,
            payload.clone(),
            transport,
            provider_health.clone(),
            provider_header_overrides.clone(),
            allow_exhaustion_rescue_probe,
            initial_handoff.take(),
            &mut failure_events,
            &mut carrier,
        ))
        .await
        .map_err(|error| {
            let inbound_normalization_failed = carrier
                .entry
                .as_ref()
                .is_some_and(|entry| entry.inbound_normalization_failed);
            (error, failure_events.clone(), inbound_normalization_failed)
        })?;
        let Some(round) = carrier.round.take() else {
            // 没有发布 round：SSE 交付或失败出口。当前结果就是最终结果。
            let mut output = output;
            C::attach_failure_observability(
                &mut output,
                &failure_events,
                carrier
                    .entry
                    .as_ref()
                    .and_then(|entry| entry.selected_for_observability.as_ref()),
            );
            if !carrier.accumulated_trace.is_empty() {
                C::attach_refill_observability(
                    &mut output,
                    &carrier.accumulated_trace,
                    carrier.accumulated_attempts,
                    &carrier.accumulated_failures,
                );
            }
            C::attach_refill_prefix(
                &mut output,
                &carrier.accumulated_items,
                carrier.accumulated_usage.as_ref(),
            );
            return Ok((output, failure_events));
        };
        let disposition = if refill_enabled {
            super::resp_chat_process_03_governed::decide_v3_chat_process_refill(
                round.facts.has_tool_calls,
                round.facts.has_source_summary,
                round.response_completed,
                carrier.request_execution_control.refill_used(),
                max_refills,
            )
        } else {
            super::common::V3ChatProcessRefillDisposition::Deliver
        };
        let mut continued = false;
        if disposition == super::common::V3ChatProcessRefillDisposition::RequestRefill {
            if let Ok(next_payload) =
                super::resp_chat_process_03_governed::build_v3_chat_process_refill_continuation_request(
                    C::ENTRY_PROTOCOL,
                    &payload,
                    &round.finalized_response,
                )
            {
                // 请求作用域的取消见证只有驻留截止时间；已过期就交付当前真实结果，
                // 不再发起新执行。
                if carrier.request_execution_control.deadline_unix_ms().is_ok()
                    && carrier
                        .request_execution_control
                        .try_admit_refill(max_refills)
                {
                    carrier.request_execution_control.begin_refill_execution();
                    let mut evidence = C::take_refill_round_evidence(&mut output);
                    if let Some(attempts) = evidence.attempts {
                        carrier.accumulated_attempts = Some(
                            carrier.accumulated_attempts.unwrap_or(0).saturating_add(attempts),
                        );
                    }
                    carrier.accumulated_trace.append(&mut evidence.trace);
                    carrier
                        .accumulated_failures
                        .append(&mut evidence.failures);
                    carrier.accumulated_items.extend(
                        super::resp_chat_process_03_governed::
                            collect_v3_chat_process_business_output_items(
                                &round.finalized_response,
                            ),
                    );
                    super::resp_chat_process_03_governed::
                        accumulate_v3_chat_process_refill_usage(
                            &mut carrier.accumulated_usage,
                            super::responses_relay_runtime::extract_v3_runtime_usage_summary(
                                &round.finalized_response,
                            ),
                        );
                    (payload, carrier.request_origin_kind) = crate::operation_runner::capture_refill_client_json(
                        next_payload,
                        request_id,
                        carrier.request_execution_control.refill_used(),
                    )
                    .map_err(|error| {
                        (V3RelayCoreError::StaticRegistry(error.to_string()), failure_events.clone(), false)
                    })?;
                    carrier.accumulated_trace.push("capture_client_json");
                    continued = true;
                }
            }
        }
        if !continued {
            if !carrier.accumulated_trace.is_empty() {
                C::attach_refill_observability(
                    &mut output,
                    &carrier.accumulated_trace,
                    carrier.accumulated_attempts,
                    &carrier.accumulated_failures,
                );
            }
            C::attach_refill_prefix(
                &mut output,
                &carrier.accumulated_items,
                carrier.accumulated_usage.as_ref(),
            );
            return Ok((output, failure_events));
        }
    }
}

#[cfg(test)]
#[path = "relay_runtime_core_tests.rs"]
mod tests;
