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
    prepare_attempt_planning_once, V3PlanExecutionModePolicy, V3PlanExecutionStop,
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
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// Attempt-local timer evidence survives error conversion by protocol codecs.
/// Only the guard whose timer fired may write this observation.
#[derive(Clone, Default)]
pub(crate) struct RelayTransportTimeout(Arc<AtomicBool>);

impl RelayTransportTimeout {
    fn record(&self) {
        self.0.store(true, Ordering::Release);
    }

    fn observed(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }
}

enum V3RelayAttemptCollectFailure {
    ResponseGovernance(V3HubRelayResponseError),
    ProviderResponseBody(String),
    ProviderTransport(String),
    ClientDisconnect,
    LocalStore(V3AttemptStoreError),
    Observation(String),
}

// @table:decisions object=RelayTransportErrorCodes module=runtime-relay-core
const RELAY_TRANSPORT_ERROR_CODES: &[(&str, bool)] = &[
    ("provider_transport_error", true),
    ("provider_response_header_timeout", true),
    ("provider_request_budget_exhausted", true),
];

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

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn wrap_guarded_relay_sse_stream(
    manifest: &V3Config05ManifestPublished,
    request_id: &str,
    provider_id: &str,
    stream: V3ProviderSseStream,
    attempt_budget: &crate::nodes::V3AttemptBudget,
    sse_first_frame_elapsed: std::time::Duration,
    apply_residence_deadline: bool,
    timeout: &RelayTransportTimeout,
) -> Result<
    (
        V3ProviderSseStream,
        Arc<Mutex<Option<crate::nodes::V3AttemptStoreError>>>,
    ),
    V3RelayCoreError,
> {
    let sse_idle_timeout =
        v3_provider_sse_idle_timeout(manifest, provider_id).map_err(V3RelayCoreError::Target)?;
    let stream = if apply_residence_deadline {
        guard_v3_provider_sse_attempt_deadline(
            request_id,
            provider_id,
            stream,
            attempt_budget.residence_deadline(),
            timeout.clone(),
        )
    } else {
        stream
    };
    let stream = guard_v3_provider_sse_idle_with_first_frame_elapsed(
        request_id,
        provider_id,
        stream,
        sse_idle_timeout,
        sse_first_frame_elapsed,
        timeout.clone(),
    );
    let local_failure = Arc::new(Mutex::new(None));
    let stream = guard_v3_relay_sse_payload(
        request_id,
        provider_id,
        stream,
        attempt_budget,
        Arc::clone(&local_failure),
    );
    Ok((stream, local_failure))
}

fn take_local_sse_failure(
    local_failure: &Arc<Mutex<Option<crate::nodes::V3AttemptStoreError>>>,
) -> Option<crate::nodes::V3AttemptStoreError> {
    local_failure
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .take()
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
        &RelayTransportTimeout::default(),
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
    timeout: &RelayTransportTimeout,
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
        .map_err(|_| {
            timeout.record();
            V3ProviderError::Transport {
                request_id: request_id.to_string(),
                provider_id: provider_id.to_string(),
                reason: "provider SSE stream did not produce a first frame within timeout"
                    .to_string(),
            }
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
                    .map_err(|_| {
                        timeout.record();
                        V3ProviderError::Transport {
                            request_id: request_id.to_string(),
                            provider_id: provider_id.to_string(),
                            reason: "provider SSE stream did not produce a semantic first frame within timeout".to_string(),
                        }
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
    timeout: RelayTransportTimeout,
) -> routecodex_v3_provider_responses::V3ProviderSseStream {
    let request_id = request_id.to_string();
    let provider_id = provider_id.to_string();
    Box::pin(futures_util::stream::unfold(
        (stream, Some(deadline), false),
        move |(mut stream, deadline, timed_out)| {
            let request_id = request_id.clone();
            let provider_id = provider_id.clone();
            let timeout = timeout.clone();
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
                    Err(_) => {
                        timeout.record();
                        Some((
                            Err(V3ProviderError::Transport {
                                request_id,
                                provider_id,
                                reason: "provider SSE attempt exceeded the request residence deadline before the first frame".to_string(),
                            }),
                            (stream, None, true),
                        ))
                    }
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
        let data = crate::hub_v1::collect_v3_provider_sse_json_data_cow(frame.frame().fields());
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
    timeout: RelayTransportTimeout,
) -> routecodex_v3_provider_responses::V3ProviderSseStream {
    guard_v3_provider_sse_idle_with_first_frame_elapsed(
        request_id,
        provider_id,
        stream,
        idle_timeout,
        std::time::Duration::ZERO,
        timeout,
    )
}

pub(crate) fn guard_v3_provider_sse_idle_with_first_frame_elapsed(
    request_id: &str,
    provider_id: &str,
    stream: routecodex_v3_provider_responses::V3ProviderSseStream,
    idle_timeout: std::time::Duration,
    first_frame_elapsed: std::time::Duration,
    timeout: RelayTransportTimeout,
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
            let timeout = timeout.clone();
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
                    Err(_) => {
                        timeout.record();
                        Some((
                            Err(V3ProviderError::Transport {
                                request_id: request_id.clone(),
                                provider_id: provider_id.clone(),
                                reason: format!(
                                    "provider SSE stream idle timeout (no frame within {}ms)",
                                    idle_timeout.as_millis()
                                ),
                            }),
                            (stream, true, first_frame_deadline, decoder),
                        ))
                    }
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
    reasoning: Option<super::req_chat_process_04_governed::V3RelayRefillReasoning>,
    pub(crate) facts: super::resp_chat_process_03_governed::V3ChatProcessGovernedFacts,
    /// 本次执行是否到达 completed 终态。
    pub(crate) response_completed: bool,
    /// 本次执行治理后的 canonical payload（仅本次执行，未合并前几轮）。
    pub(crate) finalized_response: Value,
}

/// 单个客户端请求的续杯载体，由入口调用方创建一次并在该请求的每次执行间复用，
/// 因此连续续杯额度不会在轮间被重置。骨架只写 `round`，调用方只读它并决定是否
/// 发起下一次执行。
pub(crate) struct V3RelayRefillCarrier {
    pub(crate) reasoning: Vec<super::req_chat_process_04_governed::V3RelayRefillReasoning>,
    pub(crate) request_origin_kind: crate::operation_runner::V3RequestOriginKind,
    pub(crate) restore_plan:
        Option<super::provider_req_compat_06_provider_compat::V3CompatRestorePlan>,
    pub(crate) active_keys: Option<Arc<routecodex_v3_target::V3ActiveKeySelectionState>>,
    pub(crate) request_execution_control: crate::nodes::V3RequestExecutionControl,
    /// 前几轮已完成的业务 output 项，按交付顺序存放。
    pub(crate) accumulated_items: Vec<Value>,
    /// 前几轮已完成执行的 usage 合计；`None` 表示还没有已合并的轮次。
    pub(crate) accumulated_usage: Option<V3RuntimeUsageSummary>,
    /// 骨架在成功的 JSON 出口发布；SSE 出口与失败出口不发布。
    pub(crate) round: Option<V3RelayChatProcessRound>,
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
) -> Result<V3RelayChatProcessRound, super::V3HubRelayResponseError> {
    let finalized_response = governed.finalized_payload().clone();
    let tool_calls = super::resp_chat_process_03_governed::collect_v3_governed_response_tool_calls(
        &finalized_response,
    )?;
    let governed_completed = finalized_response
        .get("status")
        .and_then(Value::as_str)
        .map(str::trim)
        == Some("completed");
    Ok(V3RelayChatProcessRound {
        reasoning: None,
        facts: super::resp_chat_process_03_governed::V3ChatProcessGovernedFacts {
            has_tool_calls: governed.previous.has_native_anthropic_search_result()
                || !tool_calls.is_empty(),
            has_source_summary,
        },
        response_completed: governed_completed || source_terminal_completed,
        finalized_response,
    })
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
    validate_current_turn_data_images: bool,
    trace: &mut Vec<&'static str>,
) -> Result<V3RelayRequestOutboundGraphResult, V3RelayRequestGraphError> {
    let input = req06.previous.governed_payload().clone();
    // This lookup only carries manifest data. The Compat stage consumes its
    // result after projection, preserving the first failure and typed owner.
    let target = crate::provider_target::provider_target(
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
            let mut wire =
                super::provider_req_outbound_08_wire_payload::encode_relay_provider_wire_with_image_gate(
                    request,
                    request_id,
                    target,
                    stream_intent,
                    payload,
                    validate_current_turn_data_images,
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

type RelayCompatFn =
    fn(
        super::V3ProviderRespInbound01Raw,
    ) -> Result<super::ProviderRespCompat02ProviderCompat, super::V3ProviderCompatError>;

#[allow(clippy::type_complexity)]
enum RelayResponseChipState<E, FNorm, FGov, FProj, FFrame> {
    Raw {
        resp01: super::V3ProviderRespInbound01Raw,
        defer_frame: bool,
        compat_step: super::provider_resp_compat_02_provider_compat::AdjustProviderPrivateResponseGraphOperator<RelayCompatFn>,
        norm_step: super::resp_inbound_02_normalized::NormalizeProviderResponseGraphOperator<FNorm>,
        gov_step: super::resp_chat_process_03_governed::GovernChatResponseGraphOperator<FGov>,
        proj_step: super::resp_outbound_05_client_semantic::InverseProjectClientResponseOperator<FProj>,
        frame_step:
            super::server_resp_outbound_06_client_frame::FrameCommittedClientResponseJsonOperator<FFrame>,
        map_compat_err: fn(super::V3ProviderCompatError) -> E,
        map_runner_err: fn(String) -> E,
        completed_trace: Vec<&'static str>,
    },
    CompatAdjusted {
        compat: super::ProviderRespCompat02ProviderCompat,
        defer_frame: bool,
        norm_step: super::resp_inbound_02_normalized::NormalizeProviderResponseGraphOperator<FNorm>,
        gov_step: super::resp_chat_process_03_governed::GovernChatResponseGraphOperator<FGov>,
        proj_step: super::resp_outbound_05_client_semantic::InverseProjectClientResponseOperator<FProj>,
        frame_step:
            super::server_resp_outbound_06_client_frame::FrameCommittedClientResponseJsonOperator<FFrame>,
        map_runner_err: fn(String) -> E,
        completed_trace: Vec<&'static str>,
    },
    ReadyForGovern {
        resp02: super::V3HubRespInbound02Normalized,
        defer_frame: bool,
        gov_step: super::resp_chat_process_03_governed::GovernChatResponseGraphOperator<FGov>,
        proj_step: super::resp_outbound_05_client_semantic::InverseProjectClientResponseOperator<FProj>,
        frame_step:
            super::server_resp_outbound_06_client_frame::FrameCommittedClientResponseJsonOperator<FFrame>,
        map_runner_err: fn(String) -> E,
        completed_trace: Vec<&'static str>,
    },
    Governed {
        payload: Value,
        defer_frame: bool,
        proj_step: super::resp_outbound_05_client_semantic::InverseProjectClientResponseOperator<FProj>,
        frame_step:
            super::server_resp_outbound_06_client_frame::FrameCommittedClientResponseJsonOperator<FFrame>,
        map_runner_err: fn(String) -> E,
        completed_trace: Vec<&'static str>,
    },
    Projected {
        payload: Value,
        frame_step:
            super::server_resp_outbound_06_client_frame::FrameCommittedClientResponseJsonOperator<FFrame>,
        map_runner_err: fn(String) -> E,
        completed_trace: Vec<&'static str>,
    },
}

struct RelayResponseChipOutcome<E> {
    completed_trace: Vec<&'static str>,
    result: Result<Value, E>,
}

#[allow(clippy::type_complexity)]
type RelayResponseStepResult<E, FNorm, FGov, FProj, FFrame> = Result<
    std::ops::ControlFlow<
        RelayResponseChipOutcome<E>,
        RelayResponseChipState<E, FNorm, FGov, FProj, FFrame>,
    >,
    String,
>;

fn chip_relay_resp01_compat<E, FNorm, FGov, FProj, FFrame>(
    _: &(),
    state: RelayResponseChipState<E, FNorm, FGov, FProj, FFrame>,
) -> RelayResponseStepResult<E, FNorm, FGov, FProj, FFrame> {
    use std::ops::ControlFlow::{Break, Continue};
    match state {
        RelayResponseChipState::ReadyForGovern { .. } => Ok(Continue(state)),
        RelayResponseChipState::Raw {
            resp01,
            defer_frame,
            compat_step,
            norm_step,
            gov_step,
            proj_step,
            frame_step,
            map_compat_err,
            map_runner_err,
            mut completed_trace,
        } => {
            if let Err(err) = crate::operation_runner::validate_response_stage_input(
                "adjust_provider_private_response",
                resp01.payload.0.as_ref(),
            ) {
                return Ok(Break(RelayResponseChipOutcome {
                    completed_trace,
                    result: Err(map_runner_err(err)),
                }));
            }
            let compat = match (compat_step.0)(resp01) {
                Ok(compat) => compat,
                Err(err) => {
                    return Ok(Break(RelayResponseChipOutcome {
                        completed_trace,
                        result: Err(map_compat_err(err)),
                    }))
                }
            };
            if let Err(err) = crate::operation_runner::validate_response_stage_output(
                "adjust_provider_private_response",
                compat.raw().payload.0.as_ref(),
            ) {
                return Ok(Break(RelayResponseChipOutcome {
                    completed_trace,
                    result: Err(map_runner_err(err)),
                }));
            }
            completed_trace.push("ProviderRespCompat02ProviderCompat");
            Ok(Continue(RelayResponseChipState::CompatAdjusted {
                compat,
                defer_frame,
                norm_step,
                gov_step,
                proj_step,
                frame_step,
                map_runner_err,
                completed_trace,
            }))
        }
        _ => Err("RELAY_RESPONSE_CHIP_INVALID_STEP_ORDER".into()),
    }
}

fn chip_relay_resp02_normalize<E, FNorm, FGov, FProj, FFrame>(
    _: &(),
    state: RelayResponseChipState<E, FNorm, FGov, FProj, FFrame>,
) -> RelayResponseStepResult<E, FNorm, FGov, FProj, FFrame>
where
    FNorm: FnOnce(
        super::ProviderRespCompat02ProviderCompat,
    ) -> Result<super::V3HubRespInbound02Normalized, E>,
{
    use std::ops::ControlFlow::{Break, Continue};
    match state {
        RelayResponseChipState::ReadyForGovern { .. } => Ok(Continue(state)),
        RelayResponseChipState::CompatAdjusted {
            compat,
            defer_frame,
            norm_step,
            gov_step,
            proj_step,
            frame_step,
            map_runner_err,
            mut completed_trace,
        } => {
            if let Err(err) = crate::operation_runner::validate_response_stage_input(
                "normalize_provider_response",
                compat.raw().payload.0.as_ref(),
            ) {
                return Ok(Break(RelayResponseChipOutcome {
                    completed_trace,
                    result: Err(map_runner_err(err)),
                }));
            }
            let resp02 = match (norm_step.0)(compat) {
                Ok(resp02) => resp02,
                Err(err) => {
                    return Ok(Break(RelayResponseChipOutcome {
                        completed_trace,
                        result: Err(err),
                    }))
                }
            };
            if let Err(err) = crate::operation_runner::validate_response_stage_output(
                "normalize_provider_response",
                resp02.provider_payload().as_ref(),
            ) {
                return Ok(Break(RelayResponseChipOutcome {
                    completed_trace,
                    result: Err(map_runner_err(err)),
                }));
            }
            completed_trace.push("V3HubRespInbound02Normalized");
            Ok(Continue(RelayResponseChipState::ReadyForGovern {
                resp02,
                defer_frame,
                gov_step,
                proj_step,
                frame_step,
                map_runner_err,
                completed_trace,
            }))
        }
        _ => Err("RELAY_RESPONSE_CHIP_INVALID_STEP_ORDER".into()),
    }
}

fn chip_relay_resp03_govern<E, FNorm, FGov, FProj, FFrame>(
    _: &(),
    state: RelayResponseChipState<E, FNorm, FGov, FProj, FFrame>,
) -> RelayResponseStepResult<E, FNorm, FGov, FProj, FFrame>
where
    FGov: FnOnce(
        super::V3HubRespInbound02Normalized,
    ) -> Result<super::V3HubRespChatProcess03Governed, E>,
{
    use std::ops::ControlFlow::{Break, Continue};
    let RelayResponseChipState::ReadyForGovern {
        resp02,
        defer_frame,
        gov_step,
        proj_step,
        frame_step,
        map_runner_err,
        mut completed_trace,
    } = state
    else {
        return Err("RELAY_RESPONSE_CHIP_INVALID_STEP_ORDER".into());
    };
    if let Err(err) = crate::operation_runner::validate_response_stage_input(
        "govern_chat_response",
        resp02.provider_payload().as_ref(),
    ) {
        return Ok(Break(RelayResponseChipOutcome {
            completed_trace,
            result: Err(map_runner_err(err)),
        }));
    }
    let mut resp03 = match (gov_step.0)(resp02) {
        Ok(resp03) => resp03,
        Err(err) => {
            return Ok(Break(RelayResponseChipOutcome {
                completed_trace,
                result: Err(err),
            }))
        }
    };
    let payload = Arc::unwrap_or_clone(std::mem::take(resp03.previous.provider_payload_mut()));
    if let Err(err) =
        crate::operation_runner::validate_response_stage_output("govern_chat_response", &payload)
    {
        return Ok(Break(RelayResponseChipOutcome {
            completed_trace,
            result: Err(map_runner_err(err)),
        }));
    }
    completed_trace.push("V3HubRespChatProcess03Governed");
    Ok(Continue(RelayResponseChipState::Governed {
        payload,
        defer_frame,
        proj_step,
        frame_step,
        map_runner_err,
        completed_trace,
    }))
}

fn chip_relay_resp05_project<E, FNorm, FGov, FProj, FFrame>(
    _: &(),
    state: RelayResponseChipState<E, FNorm, FGov, FProj, FFrame>,
) -> RelayResponseStepResult<E, FNorm, FGov, FProj, FFrame>
where
    FProj: FnOnce(Value) -> Result<Value, E>,
{
    use std::ops::ControlFlow::{Break, Continue};
    let RelayResponseChipState::Governed {
        payload,
        defer_frame,
        proj_step,
        frame_step,
        map_runner_err,
        mut completed_trace,
    } = state
    else {
        return Err("RELAY_RESPONSE_CHIP_INVALID_STEP_ORDER".into());
    };
    if let Err(err) = crate::operation_runner::validate_response_stage_input(
        "inverse_project_client_response",
        &payload,
    ) {
        return Ok(Break(RelayResponseChipOutcome {
            completed_trace,
            result: Err(map_runner_err(err)),
        }));
    }
    let projected = match (proj_step.0)(payload) {
        Ok(projected) => projected,
        Err(err) => {
            return Ok(Break(RelayResponseChipOutcome {
                completed_trace,
                result: Err(err),
            }))
        }
    };
    if let Err(err) = crate::operation_runner::validate_response_stage_output(
        "inverse_project_client_response",
        &projected,
    ) {
        return Ok(Break(RelayResponseChipOutcome {
            completed_trace,
            result: Err(map_runner_err(err)),
        }));
    }
    completed_trace.push("V3HubRespOutbound05ClientSemantic");
    if defer_frame {
        Ok(Break(RelayResponseChipOutcome {
            completed_trace,
            result: Ok(projected),
        }))
    } else {
        Ok(Continue(RelayResponseChipState::Projected {
            payload: projected,
            frame_step,
            map_runner_err,
            completed_trace,
        }))
    }
}

fn chip_relay_resp06_frame<E, FNorm, FGov, FProj, FFrame>(
    _: &(),
    state: RelayResponseChipState<E, FNorm, FGov, FProj, FFrame>,
) -> RelayResponseStepResult<E, FNorm, FGov, FProj, FFrame>
where
    FFrame: FnOnce(Value) -> Result<Value, String>,
{
    use std::ops::ControlFlow::Break;
    let RelayResponseChipState::Projected {
        payload,
        frame_step,
        map_runner_err,
        mut completed_trace,
    } = state
    else {
        return Err("RELAY_RESPONSE_CHIP_INVALID_STEP_ORDER".into());
    };
    if let Err(err) = crate::operation_runner::validate_response_stage_input(
        "frame_committed_client_response",
        &payload,
    ) {
        return Ok(Break(RelayResponseChipOutcome {
            completed_trace,
            result: Err(map_runner_err(err)),
        }));
    }
    let framed = match (frame_step.0)(payload) {
        Ok(framed) => framed,
        Err(err) => {
            return Ok(Break(RelayResponseChipOutcome {
                completed_trace,
                result: Err(map_runner_err(err)),
            }))
        }
    };
    if let Err(err) = crate::operation_runner::validate_response_stage_output(
        "frame_committed_client_response",
        &framed,
    ) {
        return Ok(Break(RelayResponseChipOutcome {
            completed_trace,
            result: Err(map_runner_err(err)),
        }));
    }
    completed_trace.push("V3ServerRespOutbound06ClientFrame");
    Ok(Break(RelayResponseChipOutcome {
        completed_trace,
        result: Ok(framed),
    }))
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
    FNorm: FnOnce(
        super::ProviderRespCompat02ProviderCompat,
    ) -> Result<super::V3HubRespInbound02Normalized, E>,
    FGov: FnOnce(
        super::V3HubRespInbound02Normalized,
    ) -> Result<super::V3HubRespChatProcess03Governed, E>,
    FProj: FnOnce(Value) -> Result<Value, E>,
    FFrame: FnOnce(Value) -> Result<Value, String>,
{
    let compat_step =
        super::provider_resp_compat_02_provider_compat::AdjustProviderPrivateResponseGraphOperator::new(
            super::provider_resp_compat_02_provider_compat::build_provider_resp_compat_02_from_v3_provider_resp_inbound_01 as RelayCompatFn,
        );
    let norm_step =
        super::resp_inbound_02_normalized::NormalizeProviderResponseGraphOperator::new(normalize);
    let gov_step =
        super::resp_chat_process_03_governed::GovernChatResponseGraphOperator::new(govern);
    let proj_step = super::InverseProjectClientResponseOperator::new(project);
    let frame_step =
        super::server_resp_outbound_06_client_frame::FrameCommittedClientResponseJsonOperator::new(
            frame,
        );

    let initial_state = match input {
        V3RelayResponseGraphInput::Raw(resp01) => RelayResponseChipState::Raw {
            resp01,
            defer_frame: false,
            compat_step,
            norm_step,
            gov_step,
            proj_step,
            frame_step,
            map_compat_err,
            map_runner_err,
            completed_trace: Vec::with_capacity(5),
        },
        V3RelayResponseGraphInput::RawForSse(resp01) => RelayResponseChipState::Raw {
            resp01,
            defer_frame: true,
            compat_step,
            norm_step,
            gov_step,
            proj_step,
            frame_step,
            map_compat_err,
            map_runner_err,
            completed_trace: Vec::with_capacity(4),
        },
        V3RelayResponseGraphInput::Normalized(resp02) => RelayResponseChipState::ReadyForGovern {
            resp02,
            defer_frame: false,
            gov_step,
            proj_step,
            frame_step,
            map_runner_err,
            completed_trace: Vec::with_capacity(3),
        },
        V3RelayResponseGraphInput::NormalizedForSse(resp02) => {
            RelayResponseChipState::ReadyForGovern {
                resp02,
                defer_frame: true,
                gov_step,
                proj_step,
                frame_step,
                map_runner_err,
                completed_trace: Vec::with_capacity(2),
            }
        }
    };

    let chain = crate::operation_runner::response::bind_relay_response_chain(
        chip_relay_resp01_compat::<E, FNorm, FGov, FProj, FFrame>,
        chip_relay_resp02_normalize::<E, FNorm, FGov, FProj, FFrame>,
        chip_relay_resp03_govern::<E, FNorm, FGov, FProj, FFrame>,
        chip_relay_resp05_project::<E, FNorm, FGov, FProj, FFrame>,
        chip_relay_resp06_frame::<E, FNorm, FGov, FProj, FFrame>,
    )
    .map_err(|err| map_runner_err(err.to_string()))?;

    let outcome = chain.run(&(), initial_state).map_err(map_runner_err)?;
    for stage in outcome.completed_trace {
        match stage {
            "ProviderRespCompat02ProviderCompat" => {
                trace.push("ProviderRespCompat02ProviderCompat")
            }
            "V3HubRespInbound02Normalized" => trace.push("V3HubRespInbound02Normalized"),
            "V3HubRespChatProcess03Governed" => trace.push("V3HubRespChatProcess03Governed"),
            "V3HubRespOutbound05ClientSemantic" => trace.push("V3HubRespOutbound05ClientSemantic"),
            "V3ServerRespOutbound06ClientFrame" => trace.push("V3ServerRespOutbound06ClientFrame"),
            _ => trace.push(stage),
        }
    }
    outcome.result
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum V3RelaySseMode {
    Stream,
    BufferedChunks,
    MaterializedCanonical,
}

#[derive(Default, Clone)]
pub(crate) struct V3RelayExecutionOptions {
    pub(crate) initial_selected_target:
        Option<routecodex_v3_target::V3Target10ConcreteProviderSelected>,
    pub(crate) initial_expanded: Option<routecodex_v3_target::V3Target09CandidateSetExpanded>,
    pub(crate) initial_request_local_busy_candidates: std::collections::BTreeSet<String>,
    pub(crate) auxiliary_compaction: bool,
    pub(crate) client_identity_headers: Vec<(String, String)>,
    pub(crate) observability_accumulator:
        Option<crate::runtime_timing::V3RuntimeObservabilityAccumulator>,
    pub(crate) route_policy_pending: Option<crate::route_policy::V3RoutePolicyPendingGuard>,
    pub(crate) route_policy_scope: Option<crate::route_policy::V3RoutePolicyScope>,
    pub(crate) provider_failure_event_sink: Option<V3RuntimeProviderFailureEventSink>,
    pub(crate) route_selection_event_sink: Option<V3RuntimeRouteSelectionEventSink>,
    pub(crate) allow_direct_handoff: bool,
    pub(crate) invocation_source: Option<V3HubInvocationSource>,
}

pub(crate) struct V3RelayMaterializedResponseInput<'a> {
    pub(crate) manifest: &'a V3Config05ManifestPublished,
    pub(crate) server_id: &'a str,
    pub(crate) session_id: &'a str,
    pub(crate) request_id: &'a str,
    pub(crate) provider_id: &'a str,
    pub(crate) provider_value: &'a Value,
    pub(crate) provider_wire_protocol: V3HubProviderWireProtocol,
    pub(crate) provider_response_transport_intent: V3HubTransportIntent,
    pub(crate) compatibility_profile: Option<&'a str>,
    pub(crate) tool_thinking_enabled: bool,
    pub(crate) namespace_registry:
        &'a provider_compat_core::namespace_tools::NamespaceToolIdentityRegistry,
    pub(crate) opencode_zen_tcm_bridge:
        Option<&'a provider_compat_core::opencode_zen_tcm::OpencodeZenTcmBridgeBinding>,
    pub(crate) restore_plan:
        Option<&'a super::provider_req_compat_06_provider_compat::V3CompatRestorePlan>,
    pub(crate) custom_tool_function_binding:
        Option<&'a provider_compat_core::CustomToolFunctionBinding>,
    pub(crate) is_json_body: bool,
}

pub(crate) struct V3RelayMaterializedResponseOutput {
    pub(crate) finalized_response: Value,
    pub(crate) governed_facts: super::resp_chat_process_03_governed::V3ChatProcessGovernedFacts,
    pub(crate) response_completed: bool,
    pub(crate) response_status: Option<String>,
    pub(crate) finish_reason: Option<String>,
    pub(crate) usage: Option<V3RuntimeUsageSummary>,
}

pub(crate) enum V3RelayMaterializedResponseError {
    Retryable(
        V3RelayProviderFailure,
        Option<routecodex_v3_error::V3InternalErrorCode>,
    ),
    Fatal(V3RelayCoreError),
}

pub(crate) type V3RelayMaterializeSseFuture<'a> = std::pin::Pin<
    Box<
        dyn std::future::Future<
                Output = Result<
                    Value,
                    (
                        V3RelayProviderFailure,
                        Option<routecodex_v3_error::V3InternalErrorCode>,
                    ),
                >,
            > + Send
            + 'a,
    >,
>;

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
    type SseOutcome: super::relay_runtime_shared::V3RelaySseOutcome;
    /// 请求级协议状态（Responses 保存 projection context 等；其余协议为 `()`）。
    type RequestState: Send + Default;

    const ENTRY_PROTOCOL: V3HubEntryProtocol;
    const ENTRY_KIND: &'static str;
    /// 选中候选的 wire protocol（默认按候选声明解析）。
    fn wire_protocol(
        selected: &routecodex_v3_target::V3TargetCandidate,
    ) -> Result<V3HubProviderWireProtocol, V3RelayCoreError> {
        super::provider_compat_shared::provider_wire_protocol_for_selected_candidate(selected)
            .map_err(V3RelayCoreError::Target)
    }
    /// provider_target 的 provider_type 校验（默认 None）。
    const EXPECTED_PROVIDER_TYPE: Option<&'static str> = None;

    /// 请求侧 hook profile（默认按 server 配置的 tool_thinking 开关决定）。
    fn request_hook_profile(
        manifest: &V3Config05ManifestPublished,
        server_id: &str,
        _payload: &Value,
    ) -> Result<V3HubRequestHookProfile, V3RelayCoreError> {
        Ok(
            if v3_tool_thinking_enabled_for_server(manifest, server_id) {
                V3HubRequestHookProfile::enabled().with_tool_thinking_enabled(true)
            } else {
                V3HubRequestHookProfile::disabled()
            },
        )
    }

    /// ReqInbound02 归一化（anthropic 特化：responses 语义轴断言 + anthropic 请求
    /// 结构归一化；其余协议用默认共享 builder）。
    fn req_inbound_02(
        req01: V3HubReqInbound01ClientRaw,
    ) -> Result<V3HubReqInbound02Normalized, V3RelayCoreError> {
        build_v3_hub_req_inbound_02_result_from_v3_hub_req_inbound_01(req01)
            .map_err(V3RelayCoreError::Target)
    }

    /// HTTP status 失败构造（默认共享 code-style；协议按 wire 覆载）。
    fn provider_http_failure(
        status: u16,
        body: &[u8],
        provider_id: &str,
    ) -> V3RelayProviderFailure {
        super::relay_runtime_shared::provider_http_failure(status, body, provider_id)
    }

    /// 从 endpoint path 提取 model（默认不提取）。
    fn model_from_endpoint_path(_endpoint_path: &str) -> Result<String, V3RelayCoreError> {
        Ok(String::new())
    }
    /// 校验客户端输入 payload（默认直通）。
    fn validate_client_payload(_payload: &Value) -> Result<(), V3RelayCoreError> {
        Ok(())
    }
    /// JSON 响应投影（resp01 -> 02 -> 03 -> 04 -> 05 -> 06）。
    ///
    /// `refill`：codec 读取其中前几轮业务项与 usage，在治理后、投影前合并进本次
    /// 响应；并把本次执行的 Chat Process 事实与治理后 canonical payload 写入
    /// `refill.round`，供共享续杯策略使用。
    fn project_json_response(
        _request_id: &str,
        _session_id: &str,
        _provider_value: Value,
        _provider_wire_protocol: V3HubProviderWireProtocol,
        _chat_request: &Value,
        _transport_intent: V3HubTransportIntent,
        _trace: &mut Vec<&'static str>,
        _compatibility_profile: Option<&str>,
        _tool_thinking_enabled: bool,
        _expected_model_id: &str,
        _namespace_registry: &provider_compat_core::namespace_tools::NamespaceToolIdentityRegistry,
        _refill: &mut V3RelayRefillCarrier,
    ) -> Result<Value, V3RelayCoreError> {
        Err(V3RelayCoreError::Target(
            "project_json_response is not enabled for this codec".to_string(),
        ))
    }
    /// SSE 流投影（协议特定 unfold 状态机；wire protocol 由骨架传入）。
    fn project_sse(
        _request_id: &str,
        _provider: V3ProviderSseStream,
        _provider_wire_protocol: V3HubProviderWireProtocol,
        _compatibility_profile: Option<String>,
        _tool_thinking_enabled: bool,
        _stream_observation: V3RuntimeStreamObservation,
        _client_include_usage: bool,
        _outcome: Self::SseOutcome,
    ) -> Result<V3RelayProjectedSseStream, V3RelayCoreError> {
        Err(V3RelayCoreError::Target(
            "project_sse is not enabled for this codec".to_string(),
        ))
    }
    /// 组装 JSON 成功输出（observability 由骨架统一构建，codec 只负责写入
    /// 自身 Output 结构；控制语义只走 typed observability，不进 payload）。
    fn assemble_json_output(
        _client_response: Value,
        _trace: Vec<&'static str>,
        _observability: V3RuntimeObservability,
        _provider_snapshots: V3RelayProviderSnapshots,
    ) -> Self::Output {
        unreachable!("assemble_json_output is not enabled for this codec")
    }
    /// 组装 SSE 成功输出（stream_observation 供 server 在流收口后打印
    /// usage/终态；观测只读，不改写业务字节）。
    fn assemble_sse_output(
        _sse: V3RelayCommittedSseStream,
        _trace: Vec<&'static str>,
        _observability: V3RuntimeObservability,
        _stream_observation: V3RuntimeStreamObservation,
        _provider_snapshots: V3RelayProviderSnapshots,
    ) -> Self::Output {
        unreachable!("assemble_sse_output is not enabled for this codec")
    }
    /// 组装 provider failure 输出（terminal Error06）。
    fn assemble_failure_output(
        failure: V3RelayProviderFailure,
        trace: Vec<&'static str>,
        provider_failure_events: Vec<V3RuntimeProviderFailureObservation>,
    ) -> Self::Output;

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

    fn request_compat_failure(
        stage: &'static str,
        error_type: &'static str,
        error: super::V3ProviderCompatError,
        _provider_id: &str,
    ) -> V3RelayProviderFailure {
        Self::request_failure_builder(stage, error_type, error)
    }

    const SSE_MODE: V3RelaySseMode = V3RelaySseMode::Stream;

    fn init_request_state(
        _manifest: &V3Config05ManifestPublished,
        _server_id: &str,
        _payload: &Value,
        _original_client_payload: &std::sync::Arc<Value>,
        _invocation_source: V3HubInvocationSource,
        _options: &V3RelayExecutionOptions,
    ) -> Result<Self::RequestState, V3RelayCoreError> {
        Ok(Self::RequestState::default())
    }

    fn prepare_request_state_after_govern(
        _state: &mut Self::RequestState,
        _request_outcome: &crate::hub_v1::V3HubRelayRequestOutcome,
        _drop_ctx: &crate::projection_drop_log::V3ProjectionDropContext,
        _allowed_execution_modes: &[String],
    ) -> Result<(), V3RelayCoreError> {
        Ok(())
    }

    #[allow(clippy::result_large_err)]
    fn validate_and_augment_transport_request(
        _state: &Self::RequestState,
        _provider_wire_protocol: V3HubProviderWireProtocol,
        _transport_intent: V3HubTransportIntent,
        _upstream_requires_sse: bool,
        _client_identity_headers: &[(String, String)],
        request: routecodex_v3_provider_responses::V3Transport13ResponsesHttpRequest,
        _provider_id: &str,
    ) -> Result<
        routecodex_v3_provider_responses::V3Transport13ResponsesHttpRequest,
        V3RelayProviderFailure,
    > {
        Ok(request)
    }

    #[allow(clippy::too_many_arguments)]
    fn assemble_direct_handoff_output(
        _state: &Self::RequestState,
        _protocol_decision: crate::nodes::V3Execution11ProtocolDecision,
        _retained_expanded: &routecodex_v3_target::V3Target09CandidateSetExpanded,
        _failed_candidates: &crate::hub_v1::skeleton::unified_attempt::V3UnifiedAttemptSkeleton<
            crate::hub_v1::skeleton::unified_attempt::V3SelectedWireDialect,
        >,
        _route_policy_pending: Option<crate::route_policy::V3RoutePolicyPendingGuard>,
        _route_policy_scope: Option<crate::route_policy::V3RoutePolicyScope>,
        _trace: Vec<&'static str>,
        _provider_failure_events: Vec<V3RuntimeProviderFailureObservation>,
        _observability_accumulator: crate::runtime_timing::V3RuntimeObservabilityAccumulator,
        _provider_send_attempts: usize,
        _request_execution_control: crate::nodes::V3RequestExecutionControl,
        _last_external_http: Option<routecodex_v3_error::V3ExternalHttpWitness>,
    ) -> Result<Self::Output, V3RelayCoreError> {
        Err(V3RelayCoreError::Target(
            "direct handoff is not enabled for this codec".to_string(),
        ))
    }

    fn materialize_sse_stream<'a>(
        _state: &'a Self::RequestState,
        _provider_wire_protocol: V3HubProviderWireProtocol,
        _stream: V3ProviderSseStream,
        _stream_observation: &'a V3RuntimeStreamObservation,
        _attempt_drop_context: crate::projection_drop_log::V3ProjectionDropContext,
        _request_id: &'a str,
        _provider_id: &'a str,
    ) -> V3RelayMaterializeSseFuture<'a> {
        Box::pin(async {
            Err((
                provider_request_failure(
                    "V3ProviderRespInbound01Raw",
                    "provider_response_error",
                    "materialized SSE is not enabled for this codec",
                ),
                None,
            ))
        })
    }

    #[allow(clippy::result_large_err)]
    fn project_materialized_response(
        _state: &Self::RequestState,
        _input: V3RelayMaterializedResponseInput<'_>,
        _trace: &mut Vec<&'static str>,
    ) -> Result<V3RelayMaterializedResponseOutput, V3RelayMaterializedResponseError> {
        Err(V3RelayMaterializedResponseError::Fatal(
            V3RelayCoreError::Target(
                "materialized response projection is not enabled for this codec".to_string(),
            ),
        ))
    }

    #[allow(clippy::too_many_arguments)]
    fn assemble_materialized_output(
        _state: &Self::RequestState,
        _finalized_response: Value,
        _client_transport_intent: V3HubTransportIntent,
        _attempt_budget: crate::nodes::V3AttemptBudget,
        _trace: Vec<&'static str>,
        _observability: V3RuntimeObservability,
        _stream_observation: Option<V3RuntimeStreamObservation>,
        _request_execution_control: crate::nodes::V3RequestExecutionControl,
    ) -> Result<Self::Output, V3RelayCoreError> {
        Err(V3RelayCoreError::Target(
            "materialized output assembly is not enabled for this codec".to_string(),
        ))
    }

    fn assemble_failure_output_with_context(
        failure: V3RelayProviderFailure,
        trace: Vec<&'static str>,
        provider_failure_events: Vec<V3RuntimeProviderFailureObservation>,
        _observability: Option<V3RuntimeObservability>,
        _stream_observation: Option<V3RuntimeStreamObservation>,
    ) -> Self::Output {
        Self::assemble_failure_output(failure, trace, provider_failure_events)
    }

    fn project_buffered_sse_response<'a>(
        _request_id: &'a str,
        _capture_source: &'a mut (dyn FnMut(&Value) + Send),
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
}

/// relay 统一主循环骨架。
///
/// 生命周期（VR 重试 loop / provider action recovery / 错误策略循环）只在本函数；
/// 骨架上的逻辑（共享辅助、codec 方法）不持有生命周期。
pub(crate) fn allowed_execution_modes_for_relay_server(
    manifest: &V3Config05ManifestPublished,
    server_id: &str,
) -> Result<Vec<String>, V3RelayCoreError> {
    let server = manifest
        .servers
        .get(server_id)
        .ok_or_else(|| V3RelayCoreError::Target(format!("server {server_id} missing")))?;
    Ok(server
        .execution
        .as_ref()
        .map(|execution| execution.allowed_modes.clone())
        .unwrap_or_else(|| vec!["relay".to_string()]))
}

pub(crate) fn map_relay_plan_stop_to_failure<C: V3RelayProtocolCodec>(
    stop: V3PlanExecutionStop,
    request_execution_control: &mut crate::execution_control::V3RequestExecutionControl,
    last_external_http: Option<&routecodex_v3_error::V3ExternalHttpWitness>,
    transport_intent: V3HubTransportIntent,
    attempts: usize,
) -> Result<(V3RelayProviderFailure, Option<V3RuntimeObservability>), V3RelayCoreError> {
    let transport_label = if transport_intent == V3HubTransportIntent::Sse {
        "sse"
    } else {
        "json"
    };
    match stop {
        V3PlanExecutionStop::Failed(source)
            if source.code == PLANNING_RESIDENCE_DEADLINE_EXCEEDED =>
        {
            let mut failure = C::request_failure_builder(
                source.source_stage,
                PLANNING_RESIDENCE_DEADLINE_EXCEEDED,
                &source.message,
            );
            if C::ENTRY_PROTOCOL == V3HubEntryProtocol::Responses {
                failure.status = 598;
            }
            let obs = V3RuntimeObservability {
                entry_protocol: C::ENTRY_KIND.to_string(),
                execution_mode: "relay".to_string(),
                transport: transport_label.to_string(),
                attempts: Some(attempts),
                ..V3RuntimeObservability::default()
            };
            // This local planning failure has no HTTP witness of its own.
            Ok((
                super::relay_runtime_shared::terminalize_provider_failure_with_source(
                    failure,
                    Some(source),
                    None,
                ),
                Some(obs),
            ))
        }
        V3PlanExecutionStop::Failed(source) => Err(V3RelayCoreError::Target(format!(
            "{}: {}",
            source.code, source.message
        ))),
        V3PlanExecutionStop::OperatorFault(fault) => Ok((
            match last_external_http {
                Some(head) => terminalize_provider_failure(
                    super::relay_runtime_shared::provider_operator_fault_failure(fault),
                    Some(head.clone()),
                ),
                None => super::relay_runtime_shared::provider_operator_fault_failure(fault),
            },
            None,
        )),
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
            let obs = V3RuntimeObservability {
                entry_protocol: C::ENTRY_KIND.to_string(),
                execution_mode: "relay".to_string(),
                transport: transport_label.to_string(),
                routing_group_id: Some(exhaustion.route.routing_group_id.clone()),
                route_classification_reason: Some(
                    exhaustion.route.route_classification_reason.clone(),
                ),
                pool_id: Some(exhaustion.route.pool_id.clone()),
                response_status: Some("error".to_string()),
                attempts: Some(attempts),
                unavailable_candidates: exhaustion.attempted_candidates.clone(),
                ..V3RuntimeObservability::default()
            };
            let (_, source, witness) =
                request_execution_control.take_failure_for_exhaustion(source);
            Ok((
                super::relay_runtime_shared::terminalize_provider_failure_with_source(
                    failure, source, witness,
                ),
                Some(obs),
            ))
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
    execute_v3_relay_runtime_core_with_options::<C, T>(
        manifest,
        server_id,
        failure_session_scope,
        request_id,
        endpoint_path,
        execution_mode,
        payload,
        transport,
        provider_health,
        provider_header_overrides,
        allow_exhaustion_rescue_probe,
        initial_handoff,
        failure_events,
        refill,
        V3RelayExecutionOptions::default(),
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn execute_v3_relay_runtime_core_with_options<C, T>(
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
    refill: &mut V3RelayRefillCarrier,
    options: V3RelayExecutionOptions,
) -> Result<C::Output, V3RelayCoreError>
where
    C: V3RelayProtocolCodec,
    T: ResponsesTransport,
{
    let mut fsm_driver = crate::operation_runner::V3RequestExecutionDriver::start(
        request_id,
        format!("relay-{:?}-{request_id}", C::ENTRY_PROTOCOL),
        refill.request_origin_kind,
    )
    .map_err(|error| V3RelayCoreError::ExecutionControl(error.to_string()))?;
    let result = Box::pin(execute_v3_relay_runtime_core_resident::<C, T>(
        manifest,
        server_id,
        failure_session_scope,
        request_id,
        endpoint_path,
        execution_mode,
        payload,
        transport,
        provider_health,
        provider_header_overrides,
        allow_exhaustion_rescue_probe,
        initial_handoff,
        failure_events,
        refill,
        options,
        &mut fsm_driver,
    ))
    .await;
    finalize_relay_request(&mut fsm_driver, request_id, result.is_ok(), None);
    result
}

fn finalize_relay_request(
    driver: &mut crate::operation_runner::V3RequestExecutionDriver,
    request_id: &str,
    output_ready: bool,
    failure: Option<&V3RelayProviderFailure>,
) {
    if driver.finalize_receipt().is_some() {
        return;
    }
    let reason = crate::operation_runner::derive_request_finalize_reason(
        output_ready && failure.is_none(),
        false,
        failure.and_then(|failure| failure.terminal_disposition.as_ref()),
        failure.and_then(|failure| {
            failure
                .terminal_projection
                .as_ref()
                .map(|projection| &projection.diagnostic_source)
                .or(failure.attempt_source.as_ref())
        }),
    );
    if let Err(error) = driver.finalize(reason) {
        eprintln!(
            "[request-fsm] relay finalize failed req={request_id} reason={reason:?}: {error}"
        );
    }
}

#[allow(clippy::too_many_arguments)]
async fn execute_v3_relay_runtime_core_resident<C, T>(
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
    refill: &mut V3RelayRefillCarrier,
    options: V3RelayExecutionOptions,
    fsm_driver: &mut crate::operation_runner::V3RequestExecutionDriver,
) -> Result<C::Output, V3RelayCoreError>
where
    C: V3RelayProtocolCodec,
    T: ResponsesTransport,
{
    compile_v3_hub_v1_static_registry()
        .map_err(|error| V3RelayCoreError::StaticRegistry(error.to_string()))?;
    let client_has_tools =
        super::resp_chat_process_03_governed::v3_chat_process_request_has_client_tools(&payload);
    let mut trace = Vec::with_capacity(17);
    let active_keys = refill.active_keys.clone();
    let (handoff_timing, mut initial_busy, mut retry_selected) =
        relay_handoff_entry_state(initial_handoff.as_ref());
    initial_busy.extend(
        options
            .initial_request_local_busy_candidates
            .iter()
            .cloned(),
    );
    let observability_accumulator = options
        .observability_accumulator
        .clone()
        .unwrap_or_else(crate::runtime_timing::V3RuntimeObservabilityAccumulator::start);
    let runtime_timing = if options.observability_accumulator.is_some() {
        observability_accumulator.timing()
    } else {
        handoff_timing
    };
    let mut failed_candidates = super::skeleton::unified_attempt::V3UnifiedAttemptSkeleton::<
        super::skeleton::unified_attempt::V3SelectedWireDialect,
    >::new(initial_busy);
    let mut initial_selected_target = options.initial_selected_target.clone();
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
    let invocation_source = options.invocation_source.unwrap_or_else(|| {
        if refill.request_origin_kind
            == crate::operation_runner::V3RequestOriginKind::InternalFollowup
        {
            V3HubInvocationSource::Refill
        } else {
            V3HubInvocationSource::Client
        }
    });
    let req01 = build_v3_hub_req_inbound_01_client_raw(
        payload,
        C::ENTRY_PROTOCOL,
        invocation_source,
        transport_intent,
    );
    trace.push("V3HubReqInbound01ClientRaw");
    // stage-3 丢弃上下文：ReqInbound02 会用 canonical 覆盖 `payload`，此处先保留
    // 客户端原始 payload 的 Arc 句柄。
    let raw = std::sync::Arc::clone(&req01.payload.0);
    let mut request_state =
        C::init_request_state(manifest, server_id, &raw, &raw, invocation_source, &options)?;
    let source_estimated_turns = if options.initial_expanded.is_some() {
        None
    } else {
        Some(crate::nodes::estimate_history_turns(&raw, C::ENTRY_KIND))
    };
    let drop_ctx = crate::projection_drop_log::V3ProjectionDropContext::from_manifest(
        manifest, server_id, request_id, raw,
    );
    let deterministic_sample = v3_relay_provider_target_selection_sample(request_id);
    let resolve_mode = if let Some(expanded) = options.initial_expanded.as_ref() {
        crate::operation_runner::V3ResolveTargetExecutionMode::CapturedHandoff {
            opaque_hit: expanded.route.clone(),
            route_policy_pending: options.route_policy_pending.clone(),
            route_policy_scope: options.route_policy_scope.clone(),
        }
    } else if let Some(handoff) = initial_handoff.as_ref() {
        crate::operation_runner::V3ResolveTargetExecutionMode::CapturedHandoff {
            opaque_hit: handoff.expanded.route.clone(),
            route_policy_pending: handoff.route_policy_pending.clone(),
            route_policy_scope: handoff.route_policy_scope.clone(),
        }
    } else {
        crate::operation_runner::V3ResolveTargetExecutionMode::RelayFresh {
            manifest: std::sync::Arc::new(manifest.clone()),
            server_id: server_id.to_string(),
            entry_kind: C::ENTRY_KIND.to_string(),
            endpoint_path: endpoint_path.to_string(),
            requested_model: (C::ENTRY_PROTOCOL == V3HubEntryProtocol::Gemini)
                .then_some(requested_model),
            source_estimated_turns,
            is_compaction: options.auxiliary_compaction,
            deterministic_sample,
        }
    };
    let ingress_image_history = refill.request_execution_control.image_history.clone();
    use super::relay_request_ingress::{run_v3_relay_request_ingress, V3RelayRequestIngressError};
    use crate::operation_runner::V3ResolveTargetOperatorError;
    let (req02, resolved_target) = match run_v3_relay_request_ingress(
        req01,
        |request| {
            C::validate_client_payload(&request.payload.0)?;
            C::req_inbound_02(request)
        },
        resolve_mode,
        move |payload| {
            crate::image_history::has_unprojected_history_images(
                payload,
                ingress_image_history.as_ref(),
            )
        },
        &mut trace,
    ) {
        Ok(ingress) => ingress,
        Err(V3RelayRequestIngressError::Normalize(error)) => return Err(error),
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
            let failure = super::relay_runtime_shared::provider_operator_fault_failure(fault);
            finalize_relay_request(fsm_driver, request_id, true, Some(&failure));
            return Ok(C::assemble_failure_output_with_context(
                failure,
                trace,
                std::mem::take(failure_events),
                None,
                None,
            ));
        }
    };
    let route_policy_pending = resolved_target
        .route_policy_pending
        .or_else(|| options.route_policy_pending.clone());
    let route_policy_scope = options.route_policy_scope.clone();
    if execution_mode != V3HubExecutionMode::Relay {
        return Err(V3RelayCoreError::Target(format!(
            "relay runtime received non-relay execution mode: {execution_mode:?}"
        )));
    }
    let target_source = if let Some(expanded) = options.initial_expanded.clone() {
        V3PlanExecutionTargetSource::Expanded(expanded)
    } else if let Some(handoff) = initial_handoff.as_ref() {
        V3PlanExecutionTargetSource::Expanded(handoff.expanded.clone())
    } else {
        V3PlanExecutionTargetSource::OpaqueHit(resolved_target.opaque_hit)
    };
    // Reuse the incoming absolute deadline, including during initial planning.
    let mut request_execution_control = refill.request_execution_control.clone();
    let compact_generation = if options.auxiliary_compaction {
        request_execution_control.retain_compaction_generation(
            provider_health.compaction_turn_limit_generation(&failure_session_scope),
        )
    } else {
        None
    };
    let allowed_execution_modes: Vec<String> = if options.allow_direct_handoff {
        allowed_execution_modes_for_relay_server(manifest, server_id)?
    } else {
        Vec::new()
    };
    let mode_policy = if options.allow_direct_handoff {
        V3PlanExecutionModePolicy::DirectEntry {
            entry_protocol: C::ENTRY_PROTOCOL,
            allowed_modes: allowed_execution_modes.clone(),
        }
    } else {
        V3PlanExecutionModePolicy::RelayOnly {
            entry_protocol: C::ENTRY_PROTOCOL,
        }
    };
    let plan = prepare_attempt_planning_once(
        manifest,
        target_source,
        &failure_session_scope,
        &provider_health,
        active_keys.clone(),
        Some(request_execution_control.clone()),
        v3_relay_provider_policy_now_epoch_ms().map_err(V3RelayCoreError::Target)?,
        deterministic_sample,
        retry_selected
            .take()
            .or_else(|| initial_selected_target.take())
            .map(crate::operation_runner::plan_execution::V3PreferredSelection::Fresh),
        mode_policy.clone(),
        transport.is_offline(),
    );
    let govern_image_history = request_execution_control.image_history.clone();
    let (initial_plan, request_outcome) =
        match crate::operation_runner::plan_execution::await_v3_plan_execution_with_control_deadline(
            Some(
                request_execution_control
                    .attempt_budget()
                    .residence_deadline(),
            ),
            Some(&request_execution_control),
            plan_and_govern_relay_request(
                req02,
                request_hook_profile,
                govern_image_history,
                Some(&request_execution_control),
                plan,
            ),
        )
        .await
        {
            Ok(plan) => plan,
            Err(V3RelayRequestPlanningError::Govern(error)) => {
                if C::ENTRY_PROTOCOL == V3HubEntryProtocol::Responses {
                    return Err(V3RelayCoreError::Request(error));
                }
                return Err(V3RelayCoreError::Target(error.to_string()));
            }
            Err(V3RelayRequestPlanningError::Plan(stop)) => {
                let (failure, failure_obs) = map_relay_plan_stop_to_failure::<C>(
                    stop,
                    &mut request_execution_control,
                    None,
                    transport_intent,
                    observability_accumulator.attempts(),
                )?;
                finalize_relay_request(fsm_driver, request_id, true, Some(&failure));
                return Ok(C::assemble_failure_output_with_context(
                    failure,
                    trace,
                    std::mem::take(failure_events),
                    failure_obs,
                    None,
                ));
            }
        };
    let retained_expanded = initial_plan.expanded;
    failed_candidates.clear_busy_candidates();
    let planned_execution_mode = initial_plan.execution_mode;
    let mut initial_admitted = Some((initial_plan.selected, initial_plan.protocol_decision));
    trace.push("V3HubReqChatProcess04Governed");
    C::prepare_request_state_after_govern(
        &mut request_state,
        &request_outcome,
        &drop_ctx,
        &allowed_execution_modes,
    )?;
    let request_tool_thinking_enabled = request_outcome.tool_thinking_enabled();
    let req04 = request_outcome.into_governed();
    let mut req05 = build_v3_hub_req_execution_05_from_v3_hub_req_chat_process_04(
        req04,
        planned_execution_mode,
    );
    trace.push("V3HubReqExecution05Planned");
    let mut last_external_http = None;
    let mut active_episode = None::<routecodex_v3_target::V3ActiveKeyEpisode>;
    let mut active_attempt_dispatched;
    let attempt_budget = request_execution_control.attempt_budget();
    let mut provider_send_attempts = attempt_budget.transport_attempts();
    let failure_context = V3RelayProviderFailurePolicyContext {
        recovery_control: Some(&request_execution_control),
        manifest,
        captured_target_09: Some(&retained_expanded),
        failure_session_scope: failure_session_scope.clone(),
        provider_health: &provider_health,
        deterministic_sample,
    };
    let mut current_selected_observability: Option<V3RuntimeObservability>;
    let mut current_turn_images_validated = false;
    let mut consecutive_errors: u32 = 0;
    macro_rules! fail_or_continue_relay {
        ($selected:expr, $failure:expr $(,)?) => {
            fail_or_continue_relay!($selected, $failure, None, false, None)
        };
        ($selected:expr, $failure:expr, $code:expr $(,)?) => {
            fail_or_continue_relay!($selected, $failure, $code, false, None)
        };
        ($selected:expr, $failure:expr, observation: $obs:expr) => {
            fail_or_continue_relay!($selected, $failure, None, false, Some($obs))
        };
        ($selected:expr, $failure:expr, $code:expr, observation: $obs:expr) => {
            fail_or_continue_relay!($selected, $failure, $code, false, Some($obs))
        };
        ($selected:expr, $failure:expr, $code:expr, $timed_out:expr, $stream_obs:expr $(,)?) => {{
            refill.round = None;
            let local_retry_meta = {
                let c = &$selected.candidate;
                (
                    c.is_local,
                    c.concurrency_wait_until_slot,
                    c.provider_id.clone(),
                    c.auth_alias.clone(),
                    c.concurrency_backoff_ladder_ms.clone(),
                )
            };
            let failure_val = $failure;
            let prev_events_len = failure_events.len();
            let terminal_failure =
                super::relay_runtime_shared::handle_provider_failure_with_response_code_and_active_keys(
                    &failure_context,
                    $selected,
                    failure_val,
                    &mut V3RelayProviderFailurePolicyState {
                        trace: &mut trace,
                        last_external_http: &mut last_external_http,
                    },
                    &mut retry_selected,
                    failure_events,
                    $code,
                    active_keys.as_deref(),
                    active_episode.as_mut(),
                    active_attempt_dispatched,
                    $timed_out,
                )
                .await
                .map_err(|error| {
                    if C::ENTRY_PROTOCOL == V3HubEntryProtocol::Responses {
                        V3RelayCoreError::ProviderHealth(error)
                    } else {
                        V3RelayCoreError::Target(error)
                    }
                })?;
            if let (Some(sink), Some(base_obs)) = (
                options.provider_failure_event_sink.as_ref(),
                current_selected_observability.as_ref(),
            ) {
                for event in &failure_events[prev_events_len..] {
                    let mut obs = base_obs.clone();
                    obs.provider_failure_events = failure_events.clone();
                    sink(&obs, event);
                }
            }
            if let Some(terminal_failure) = terminal_failure {
                let is_retryable_source = terminal_failure.attempt_source.as_ref().is_none_or(|s| {
                    s.source_kind == routecodex_v3_error::V3ErrorSourceKind::ProviderFailure
                        || routecodex_v3_error::is_v3_recoverable_response_processing_source(s)
                });
                let retry_decision = routecodex_v3_error::backoff_chip::resolve_local_overload_retry(
                    &routecodex_v3_error::backoff_chip::V3LocalOverloadRetryFacts {
                        is_local: local_retry_meta.0,
                        wait_until_slot: local_retry_meta.1,
                        is_terminal_exhaustion: true,
                        is_retryable_source,
                        status: terminal_failure.provider_status,
                    },
                )
                .unwrap_or(
                    routecodex_v3_error::backoff_chip::V3LocalOverloadRetryDecision::PreserveTerminal,
                );
                if retry_decision
                    == routecodex_v3_error::backoff_chip::V3LocalOverloadRetryDecision::RetryWithBackoff
                {
                    failed_candidates.clear_busy_candidates();
                    retry_selected = None;
                    crate::operation_runner::plan_execution::execute_local_overload_backoff_retry(
                        &request_execution_control,
                        &local_retry_meta.2,
                        &local_retry_meta.3,
                        local_retry_meta.4.as_deref(),
                    )
                    .await;
                    continue;
                }
                let failure_obs = current_selected_observability.clone().map(|mut obs| {
                    obs.provider_failure_events = failure_events.clone();
                    obs
                });
                finalize_relay_request(fsm_driver, request_id, true, Some(&terminal_failure));
                return Ok(C::assemble_failure_output_with_context(
                    terminal_failure,
                    trace,
                    std::mem::take(failure_events),
                    failure_obs,
                    $stream_obs,
                ));
            }
            crate::operation_runner::plan_execution::apply_consecutive_error_backoff(
                active_attempt_dispatched,
                &mut consecutive_errors,
                request_execution_control
                    .attempt_budget()
                    .residence_deadline(),
            )
            .await;
            continue;
        }};
    }
    loop {
        let preferred_selected = retry_selected.take();
        let (selected, protocol_decision) = if let Some(pair) = initial_admitted.take() {
            pair
        } else {
            let expanded_source = V3PlanExecutionTargetSource::Expanded(retained_expanded.clone());
            let target_resolution = super::skeleton::unified_attempt::plan_next_candidate_attempt(
                &attempt_budget,
                Arc::unwrap_or_clone(std::mem::take(
                    &mut req05.previous.previous.previous.payload.0,
                )),
                manifest,
                &expanded_source,
                &failure_session_scope,
                &provider_health,
                active_keys.clone(),
                &mut failed_candidates,
                Some(request_execution_control.clone()),
                v3_relay_provider_policy_now_epoch_ms().map_err(V3RelayCoreError::Target)?,
                deterministic_sample,
                allow_exhaustion_rescue_probe,
                preferred_selected,
                active_episode.as_ref(),
                mode_policy.clone(),
                transport.is_offline(),
            )
            .await;
            match target_resolution {
                Ok((execution_planned_request, plan)) => {
                    req05.previous.previous.previous.payload.0 =
                        std::sync::Arc::new(execution_planned_request);
                    (plan.selected, plan.protocol_decision)
                }
                Err(stop) => {
                    let (failure, failure_obs) = map_relay_plan_stop_to_failure::<C>(
                        stop,
                        &mut request_execution_control,
                        last_external_http.as_ref(),
                        transport_intent,
                        attempt_budget.transport_attempts(),
                    )?;
                    let failure_obs = failure_obs.map(|mut obs| {
                        obs.provider_failure_events = failure_events.clone();
                        obs
                    });
                    finalize_relay_request(fsm_driver, request_id, true, Some(&failure));
                    return Ok(C::assemble_failure_output_with_context(
                        failure,
                        trace,
                        std::mem::take(failure_events),
                        failure_obs,
                        None,
                    ));
                }
            }
        };
        super::skeleton::unified_attempt::sync_active_episode(&mut active_episode, &selected);
        active_attempt_dispatched = false;
        if options.allow_direct_handoff
            && matches!(
                protocol_decision.mode,
                crate::nodes::V3Execution11ProtocolDecisionMode::SameProtocolDirect
            )
        {
            return C::assemble_direct_handoff_output(
                &request_state,
                protocol_decision,
                &retained_expanded,
                &failed_candidates,
                route_policy_pending.clone(),
                route_policy_scope.clone(),
                trace,
                std::mem::take(failure_events),
                observability_accumulator,
                provider_send_attempts,
                request_execution_control,
                last_external_http,
            );
        }
        let selected_target_provider_id = selected.candidate.provider_id.clone();
        let selected_target_interface_id = selected.candidate.interface_id.clone();
        let selected_target_auth_alias = selected.candidate.auth_alias.clone();
        let selected_target_model_id = selected.candidate.model_id.clone();
        let selected_target_compatibility_profile =
            selected.candidate.compatibility_profile.clone();
        let transport_label = if transport_intent == V3HubTransportIntent::Sse {
            "sse"
        } else {
            "json"
        };
        let mut selected_observability =
            build_v3_relay_observability(C::ENTRY_KIND, &selected, transport_label);
        selected_observability.attempts = Some(
            observability_accumulator
                .attempts()
                .saturating_add(provider_send_attempts)
                .saturating_add(failure_events.len())
                .saturating_add(1),
        );
        selected_observability.provider_failure_events = failure_events.clone();
        if let Some(sink) = options.route_selection_event_sink.as_ref() {
            sink(&selected_observability);
        }
        current_selected_observability = Some(selected_observability.clone());
        let provider_wire_protocol = match C::wire_protocol(&selected.candidate) {
            Ok(protocol) => protocol,
            Err(error) => {
                fail_or_continue_relay!(
                    selected,
                    C::request_failure_builder(
                        "V3ProviderTarget06WireProtocol",
                        "provider_wire_protocol_unsupported",
                        error,
                    )
                );
            }
        };
        let mut attempt = req05.clone();
        for saved in &refill.reasoning {
            attempt
                .previous
                .restore_refill_reasoning(&selected.candidate, saved)
                .map_err(V3RelayCoreError::StaticRegistry)?;
        }
        let req06 = build_v3_hub_req_target_06_from_v3_hub_req_execution_05(
            attempt,
            V3HubTargetResolution::Routed,
            selected.candidate.clone(),
        );
        trace.push("V3HubReqTarget06Resolved");
        let outbound_graph = match run_v3_relay_request_outbound_graph(
            req06,
            manifest,
            provider_wire_protocol,
            transport_intent,
            request_id,
            &drop_ctx,
            C::EXPECTED_PROVIDER_TYPE,
            provider_header_overrides.clone(),
            !current_turn_images_validated,
            &mut trace,
        ) {
            Ok(out) => {
                current_turn_images_validated = true;
                out
            }
            Err(V3RelayRequestGraphError::Projection(error)) => {
                fail_or_continue_relay!(
                    selected,
                    C::request_compat_failure(
                        "V3HubReqOutbound07ProviderSemantic",
                        "provider_request_projection_error",
                        error,
                        &selected_target_provider_id,
                    )
                );
            }
            Err(V3RelayRequestGraphError::Compat(error)) => {
                fail_or_continue_relay!(
                    selected,
                    C::request_compat_failure(
                        "ProviderReqCompat06ProviderCompat",
                        "provider_request_compat_error",
                        error,
                        &selected_target_provider_id,
                    )
                );
            }
            Err(V3RelayRequestGraphError::Wire(error)) => fail_or_continue_relay!(
                selected,
                C::request_failure_builder(
                    "V3ProviderReqOutbound08WirePayload",
                    "provider_request_wire_error",
                    error,
                )
            ),
            Err(V3RelayRequestGraphError::Transport(error)) => fail_or_continue_relay!(
                selected,
                C::request_failure_builder(
                    "V3ProviderReqOutbound09TransportRequest",
                    "provider_transport_request_error",
                    error,
                )
            ),
            Err(V3RelayRequestGraphError::Target(error)) => {
                return Err(V3RelayCoreError::Target(error));
            }
        };
        let upstream_requires_sse = outbound_graph.upstream_requires_sse;
        let opencode_zen_tcm_bridge = outbound_graph.opencode_zen_tcm_bridge;
        let custom_tool_function_binding = outbound_graph.custom_tool_function_binding;
        refill.restore_plan = outbound_graph.restore_plan;
        let namespace_registry = outbound_graph.namespace_registry;
        let transport_request = outbound_graph.transport_request;
        let transport_request = match bind_v3_selected_business_auth_kind(
            manifest,
            &selected.candidate,
            provider_wire_protocol,
            transport_request,
        ) {
            Ok(request) => request,
            Err(error) => fail_or_continue_relay!(
                selected,
                C::request_failure_builder(
                    "V3ProviderReqOutbound09TransportRequest",
                    "provider_transport_auth_kind_error",
                    error,
                )
            ),
        };
        let transport_request = match C::validate_and_augment_transport_request(
            &request_state,
            provider_wire_protocol,
            transport_intent,
            upstream_requires_sse,
            &options.client_identity_headers,
            transport_request,
            &selected_target_provider_id,
        ) {
            Ok(request) => request,
            Err(failure) => fail_or_continue_relay!(selected, failure),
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
        let attempt_images = super::skeleton::unified_attempt::capture_attempt_images(
            &request_execution_control,
            transport_request.body(),
            provider_wire_protocol,
        );
        let attempt_timeout = v3_relay_transport_send_timeout(
            manifest,
            &selected_target_provider_id,
            transport_request.stream_intent(),
        );
        let (transport_result, dispatched, attempt_deadline) = match failed_candidates
            .prepare_and_dispatch_provider_attempt(
                transport,
                manifest,
                request_id,
                "relay_transport_send",
                "provider response header timed out (suspected hang)",
                &selected,
                Some(&retained_expanded),
                active_keys.as_ref(),
                active_episode.as_mut(),
                &request_execution_control,
                &provider_health,
                &failure_session_scope,
                &runtime_timing,
                v3_relay_provider_policy_now_epoch_ms().map_err(V3RelayCoreError::Target)?,
                selected.route.estimated_history_turns.is_some(),
                attempt_timeout,
                transport_request,
            )
            .await
            .map_err(V3RelayCoreError::Target)?
        {
            super::skeleton::unified_attempt::V3SharedDispatchOutcome::SkipCandidate => continue,
            super::skeleton::unified_attempt::V3SharedDispatchOutcome::Completed {
                result,
                dispatched,
                attempt_deadline,
            } => (result, dispatched, attempt_deadline),
        };
        active_attempt_dispatched = dispatched;
        let transport_attempt = super::skeleton::unified_attempt::admit_dispatched_attempt(
            active_attempt_dispatched,
            &mut last_external_http,
            &attempt_budget,
            Some(fsm_driver),
            "relay",
        )
        .map_err(|error| {
            if C::ENTRY_PROTOCOL == V3HubEntryProtocol::Responses {
                V3RelayCoreError::ExecutionControl(error.to_string())
            } else {
                V3RelayCoreError::Target(format!(
                    "V3ExecutionAttemptBudget rejected provider transport attempt: {error}"
                ))
            }
        })?;
        provider_send_attempts = transport_attempt;
        let provider_raw = match super::skeleton::unified_attempt::settle_transport_result_witness(
            transport_result,
            transport_attempt,
            provider_request_snapshot.value(),
            &mut last_external_http,
            &runtime_timing,
            request_id,
            Some("relay_transport_response"),
            Some("relay_transport_error"),
        ) {
            Ok(raw) => raw,
            Err(super::skeleton::unified_attempt::V3SettledTransportError::HttpStatus {
                response,
                evidence,
            }) => {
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
                failure.failed_attempt_evidence = Some(evidence);
                fail_or_continue_relay!(selected, failure);
            }
            Err(super::skeleton::unified_attempt::V3SettledTransportError::Other {
                error,
                evidence,
            }) => {
                let mut failure = provider_runtime_failure(error, &selected_target_provider_id);
                failure.failed_attempt_evidence = evidence;
                fail_or_continue_relay!(selected, failure);
            }
        };
        let provider_status = provider_raw.status();
        let provider_id_from_raw = provider_raw.provider_id().to_string();
        let sse_first_frame_elapsed =
            std::time::Duration::from_millis(provider_raw.sse_first_frame_elapsed_ms());
        if let Some(obs) = current_selected_observability.as_mut() {
            obs.provider_status = Some(provider_status);
        }
        // Capture before governance, isolate failed attempts and publish only
        // after the common refill executor accepts the continuation.
        let mut pending_reasoning = None;
        let mut capture_source = |source: &Value| {
            pending_reasoning =
                super::req_chat_process_04_governed::V3RelayRefillReasoning::capture(
                    provider_wire_protocol,
                    &selected.candidate,
                    source,
                    &req05.previous,
                );
        };
        macro_rules! settle_relay_attempt_success {
            ($receipt:expr, $transport_label:expr, $timing_stage:expr, $finish_reason:expr, $usage:expr, $provider_response_snapshot:expr) => {{
                let success_now_ms =
                    v3_relay_provider_policy_now_epoch_ms().map_err(V3RelayCoreError::Target)?;
                failed_candidates
                    .settle_attempt_success_full(
                        &$receipt,
                        &provider_health,
                        &request_execution_control,
                        &failure_session_scope,
                        &selected,
                        active_keys.as_deref(),
                        active_episode.as_mut(),
                        route_policy_pending.as_ref(),
                        request_id,
                        $timing_stage,
                        success_now_ms,
                        true,
                        true,
                    )
                    .map_err(|(_stage, error)| {
                        if C::ENTRY_PROTOCOL == V3HubEntryProtocol::Responses {
                            V3RelayCoreError::ProviderHealth(error)
                        } else {
                            V3RelayCoreError::Target(error)
                        }
                    })?;
                if let Some(round) = &mut refill.round {
                    round.reasoning = pending_reasoning.and_then(|source| {
                        source.finish(&round.finalized_response, &req05.previous)
                    });
                }
                let mut observability =
                    build_v3_relay_observability(C::ENTRY_KIND, &selected, $transport_label);
                observability.provider_status = Some(provider_status);
                observability.response_status = Some("completed".to_string());
                observability.finish_reason = $finish_reason;
                observability.usage = $usage;
                observability.timing =
                    runtime_timing.finish_runtime_nonfatal(request_id, $timing_stage);
                observability.provider_failure_events = std::mem::take(failure_events);
                let snapshots = V3RelayProviderSnapshots {
                    provider_request:
                        super::skeleton::unified_attempt::should_capture_provider_snapshot(
                            manifest,
                            &request_execution_control,
                            "provider-request",
                        )
                        .then(|| provider_request_snapshot.value()),
                    provider_response: $provider_response_snapshot,
                };
                (observability, snapshots)
            }};
        }
        macro_rules! complete_materialized_response {
            ($provider_value:expr, $is_json_body:expr, $receipt:expr, $stream_obs_opt:expr, $client_has_tools:expr) => {{
                capture_source(&$provider_value);
                let projected = match C::project_materialized_response(
                    &request_state,
                    V3RelayMaterializedResponseInput {
                        manifest,
                        server_id,
                        session_id: failure_session_scope.session_id(),
                        request_id,
                        provider_id: &selected_target_provider_id,
                        provider_value: &$provider_value,
                        provider_wire_protocol,
                        provider_response_transport_intent: if $is_json_body {
                            V3HubTransportIntent::Json
                        } else {
                            V3HubTransportIntent::Sse
                        },
                        compatibility_profile: selected_target_compatibility_profile.as_deref(),
                        tool_thinking_enabled: request_tool_thinking_enabled,
                        namespace_registry: &namespace_registry,
                        opencode_zen_tcm_bridge: opencode_zen_tcm_bridge.as_ref(),
                        restore_plan: refill.restore_plan.as_ref(),
                        custom_tool_function_binding: custom_tool_function_binding.as_ref(),
                        is_json_body: $is_json_body,
                    },
                    &mut trace,
                ) {
                    Ok(out) => out,
                    Err(V3RelayMaterializedResponseError::Retryable(mut failure, code)) => {
                        attach_stream_provider_status_if_applicable(&mut failure, provider_status);
                        fail_or_continue_relay!(selected, failure, code);
                    }
                    Err(V3RelayMaterializedResponseError::Fatal(error)) => return Err(error),
                };
                let max_refills =
                    super::resp_chat_process_03_governed::v3_chat_process_refill_max_consecutive();
                let has_complete_nonempty_answer = projected.response_completed
                    && super::resp_chat_process_03_governed::v3_chat_process_response_has_complete_nonempty_answer(
                        &projected.finalized_response,
                    );
                let disposition =
                    super::resp_chat_process_03_governed::decide_v3_chat_process_refill(
                        projected.governed_facts.has_tool_calls,
                        projected.governed_facts.has_source_summary,
                        projected.response_completed,
                        $client_has_tools,
                        has_complete_nonempty_answer,
                        request_execution_control.refill_used(),
                        max_refills,
                    );
                if disposition == super::common::V3ChatProcessRefillDisposition::RequestRefill {
                    refill.round = Some(V3RelayChatProcessRound {
                        reasoning: None,
                        finalized_response: projected.finalized_response.clone(),
                        facts: projected.governed_facts.clone(),
                        response_completed: projected.response_completed,
                    });
                }
                let timing_stage = if $is_json_body {
                    "responses_relay_complete"
                } else {
                    "responses_relay_sse_closeout"
                };
                let (mut observability, _snapshots) = settle_relay_attempt_success!(
                    $receipt,
                    transport_label,
                    timing_stage,
                    projected.finish_reason,
                    projected.usage,
                    None
                );
                observability.attempts = selected_observability.attempts;
                observability.provider_id = Some(provider_id_from_raw);
                observability.response_status = projected.response_status;
                super::skeleton::unified_attempt::record_attempt_images_success(
                    &request_execution_control,
                    &$receipt,
                    attempt_images,
                );
                if let Some(generation) = compact_generation.filter(|_| {
                    disposition != super::common::V3ChatProcessRefillDisposition::RequestRefill
                        && super::v3_responses_compact_summary_completed(
                            &projected.finalized_response,
                        )
                }) {
                    provider_health.clear_turn_limits_after_compaction(
                        &failure_session_scope,
                        generation,
                        &$receipt,
                    );
                }
                let stream_obs_opt: Option<V3RuntimeStreamObservation> = $stream_obs_opt;
                if let Some(stream_obs) = stream_obs_opt.as_ref() {
                    stream_obs
                        .record_provider_event_json(&serde_json::json!({
                            "type": "response.completed",
                            "response": projected.finalized_response.clone()
                        }))
                        .map_err(V3RelayCoreError::ProviderResponseEventCodec)?;
                    if observability.finish_reason.is_none() {
                        observability.finish_reason = stream_obs
                            .snapshot()
                            .ok()
                            .and_then(|snapshot| snapshot.finish_reason);
                    }
                    if let Some(finish_reason) = observability.finish_reason.as_deref() {
                        stream_obs
                            .record_finish_reason(finish_reason)
                            .map_err(V3RelayCoreError::ProviderResponseEventCodec)?;
                    }
                    if observability.usage.is_none() {
                        observability.usage = stream_obs
                            .snapshot()
                            .ok()
                            .and_then(|snapshot| snapshot.usage);
                    }
                    if let Some(timing) = observability.timing {
                        if let Err(error) = stream_obs.record_timing(timing) {
                            eprintln!(
                                "[runtime-timing] non-fatal stream_observation warning req={request_id}: {error}"
                            );
                        }
                    }
                }
                let final_stream_obs = if !$is_json_body
                    && transport_intent == V3HubTransportIntent::Sse
                {
                    stream_obs_opt
                } else {
                    None
                };
                return C::assemble_materialized_output(
                    &request_state,
                    projected.finalized_response,
                    transport_intent,
                    attempt_budget,
                    trace,
                    observability,
                    final_stream_obs,
                    request_execution_control,
                );
            }};
        }
        let first_provider_attempt = provider_send_attempts == 1;
        match provider_raw.into_body() {
            V3ProviderResponseBody::Json(bytes) => {
                let provider_value: Value = match serde_json::from_slice(&bytes) {
                    Ok(value) => value,
                    Err(error) => {
                        let mut failure = provider_runtime_failure(
                            V3ProviderError::ResponseBody {
                                request_id: request_id.to_string(),
                                provider_id: selected_target_provider_id.clone(),
                                reason: format!("provider JSON response decode failed: {error}"),
                            },
                            &selected_target_provider_id,
                        );
                        attach_stream_provider_status_if_applicable(&mut failure, provider_status);
                        fail_or_continue_relay!(selected, failure);
                    }
                };
                if C::SSE_MODE == V3RelaySseMode::MaterializedCanonical {
                    let receipt =
                        crate::nodes::V3AttemptSuccessReceipt::from_buffered_terminal_attempt();
                    complete_materialized_response!(
                        provider_value,
                        true,
                        receipt,
                        None,
                        client_has_tools
                    );
                }
                let provider_response_snapshot =
                    super::skeleton::unified_attempt::should_capture_provider_snapshot(
                        manifest,
                        &request_execution_control,
                        "provider-response",
                    )
                    .then(|| provider_value.clone());
                let has_business_content =
                    v3_provider_json_attempt_has_deliverable_business_content(
                        provider_wire_protocol,
                        &provider_value,
                    );
                let projection = if has_business_content {
                    capture_source(&provider_value);
                    C::project_json_response(
                        request_id,
                        failure_session_scope.session_id(),
                        provider_value,
                        provider_wire_protocol,
                        &req05.previous.previous.previous.payload.0,
                        if C::SSE_MODE == V3RelaySseMode::BufferedChunks {
                            transport_intent
                        } else {
                            V3HubTransportIntent::Json
                        },
                        &mut trace,
                        selected_target_compatibility_profile.as_deref(),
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
                let (client_response, framed_stream) = match projection.and_then(|response| {
                    C::frame_buffered_response(response, transport_intent, &attempt_budget)
                }) {
                    Ok(client_response) => client_response,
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
                        attach_stream_provider_status_if_applicable(&mut failure, provider_status);
                        fail_or_continue_relay!(selected, failure, response_processing_code);
                    }
                };
                if framed_stream.is_some() {
                    trace.push("V3ServerRespOutbound06ClientFrame");
                }
                let attempt_success_receipt =
                    crate::nodes::V3AttemptSuccessReceipt::from_buffered_terminal_attempt();
                let (observability, snapshots) = settle_relay_attempt_success!(
                    attempt_success_receipt,
                    if transport_intent == V3HubTransportIntent::Sse {
                        "sse"
                    } else {
                        "json"
                    },
                    "relay_json_closeout",
                    read_v3_runtime_finish_reason(&client_response),
                    extract_v3_runtime_usage_summary(&client_response),
                    provider_response_snapshot
                );
                let output =
                    C::assemble_json_output(client_response, trace, observability, snapshots);
                return Ok(C::finalize_buffered_output(output, framed_stream, None));
            }
            V3ProviderResponseBody::Sse(stream)
                if C::SSE_MODE == V3RelaySseMode::MaterializedCanonical =>
            {
                // A successor owns a fresh Provider timeout even after local residence expires.
                let (stream, local_failure) = wrap_guarded_relay_sse_stream(
                    manifest,
                    request_id,
                    &selected_target_provider_id,
                    stream,
                    &attempt_budget,
                    sse_first_frame_elapsed,
                    first_provider_attempt,
                    &RelayTransportTimeout::default(),
                )?;
                let attempt_drop_context = drop_ctx
                    .clone()
                    .with_attempt_target(&selected.route.pool_id, &selected_target_provider_id);
                let stream_observation = V3RuntimeStreamObservation::default()
                    .with_projection_drop_context(attempt_drop_context.clone());
                let provider_value_result = C::materialize_sse_stream(
                    &request_state,
                    provider_wire_protocol,
                    stream,
                    &stream_observation,
                    attempt_drop_context,
                    request_id,
                    &selected_target_provider_id,
                )
                .await;
                if let Some(error) = take_local_sse_failure(&local_failure) {
                    return Err(V3RelayCoreError::ExecutionControlResponse(
                        error.to_string(),
                    ));
                }
                let provider_value = match provider_value_result {
                    Ok(value) => value,
                    Err((mut failure, response_processing_code)) => {
                        attach_stream_provider_status_if_applicable(&mut failure, provider_status);
                        fail_or_continue_relay!(
                            selected,
                            failure,
                            response_processing_code,
                            observation: stream_observation
                        );
                    }
                };
                let receipt =
                    crate::nodes::V3AttemptSuccessReceipt::from_protocol_terminal_attempt();
                complete_materialized_response!(
                    provider_value,
                    false,
                    receipt,
                    Some(stream_observation),
                    client_has_tools
                );
            }
            V3ProviderResponseBody::Sse(stream)
                if C::SSE_MODE == V3RelaySseMode::BufferedChunks =>
            {
                let timeout = RelayTransportTimeout::default();
                let (mut stream, local_failure) = wrap_guarded_relay_sse_stream(
                    manifest,
                    request_id,
                    &selected_target_provider_id,
                    stream,
                    &attempt_budget,
                    sse_first_frame_elapsed,
                    first_provider_attempt,
                    &timeout,
                )?;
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
                if let Some(error) = take_local_sse_failure(&local_failure) {
                    return Err(V3RelayCoreError::ExecutionControlResponse(
                        error.to_string(),
                    ));
                }
                if let Some(error) = chunk_error {
                    let failure = provider_runtime_failure(error, &selected_target_provider_id);
                    fail_or_continue_relay!(selected, failure, None, timeout.observed(), None);
                }
                let provider_response_snapshot =
                    super::skeleton::unified_attempt::should_capture_provider_snapshot(
                        manifest,
                        &request_execution_control,
                        "provider-response",
                    )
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
                    &mut capture_source,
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
                    C::frame_buffered_response(response, transport_intent, &attempt_budget)
                        .map(|(response, stream)| (response, stream, observation))
                });
                let (client_response, framed_stream, stream_observation) = match projected {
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
                        attach_stream_provider_status_if_applicable(&mut failure, provider_status);
                        fail_or_continue_relay!(selected, failure, response_processing_code);
                    }
                };
                if framed_stream.is_some() {
                    trace.push("V3ServerRespOutbound06ClientFrame");
                }
                let attempt_success_receipt =
                    crate::nodes::V3AttemptSuccessReceipt::from_buffered_terminal_attempt();
                let (observability, snapshots) = settle_relay_attempt_success!(
                    attempt_success_receipt,
                    if transport_intent == V3HubTransportIntent::Sse {
                        "sse"
                    } else {
                        "json"
                    },
                    "relay_json_closeout",
                    read_v3_runtime_finish_reason(&client_response),
                    extract_v3_runtime_usage_summary(&client_response),
                    provider_response_snapshot
                );
                let output =
                    C::assemble_json_output(client_response, trace, observability, snapshots);
                return Ok(C::finalize_buffered_output(
                    output,
                    framed_stream,
                    Some(stream_observation),
                ));
            }
            V3ProviderResponseBody::Sse(stream) => {
                // 首帧守卫：provider SSE 首帧错误/空流/挂起在响应头前被捕获，
                // 走 provider 失败策略切 provider（客户端无感，对话不断流）。
                let sse_first_frame_timeout_ms = manifest
                    .providers
                    .get(&selected_target_provider_id)
                    .and_then(|provider| provider.sse_first_frame_timeout_ms);
                let timeout = RelayTransportTimeout::default();
                let stream = if first_provider_attempt {
                    guard_v3_provider_sse_attempt_deadline(
                        request_id,
                        &selected_target_provider_id,
                        stream,
                        attempt_budget.residence_deadline(),
                        timeout.clone(),
                    )
                } else {
                    stream
                };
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
                        &timeout,
                    ),
                )
                .await
                {
                    Err(_) => {
                        timeout.record();
                        Err(V3ProviderError::Transport {
                            request_id: request_id.to_string(),
                            provider_id: selected_target_provider_id.clone(),
                            reason: format!(
                                "provider SSE stream exceeded the configured request timeout ({}ms) before first frame",
                                attempt_timeout.as_millis()
                            ),
                        })
                    }
                    Ok(stream) => stream,
                };
                let guarded_stream = match first_frame_result {
                    Ok(stream) => stream,
                    Err(error @ V3ProviderError::ClientDisconnect { .. }) => {
                        // The client owns this lifecycle termination. Do not feed it
                        // into provider Error01-05, health, retry, or reselect.
                        let failure = provider_runtime_failure(error, &selected_target_provider_id);
                        finalize_relay_request(fsm_driver, request_id, true, Some(&failure));
                        return Ok(C::assemble_failure_output(
                            failure,
                            trace,
                            std::mem::take(failure_events),
                        ));
                    }
                    Err(error) => {
                        let mut failure =
                            provider_runtime_failure(error, &selected_target_provider_id);
                        attach_stream_provider_status_if_applicable(&mut failure, provider_status);
                        fail_or_continue_relay!(selected, failure, None, timeout.observed(), None);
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
                    timeout.clone(),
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
                    if let Some(error) = take_local_sse_failure(&local_failure) {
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
                            let snapshot =
                                super::skeleton::unified_attempt::should_capture_provider_snapshot(
                                    manifest,
                                    &request_execution_control,
                                    "provider-response",
                                )
                                .then(|| value.clone());
                            capture_source(&value);
                            match C::project_json_response(
                                request_id,
                                failure_session_scope.session_id(),
                                value,
                                provider_wire_protocol,
                                &req05.previous.previous.previous.payload.0,
                                V3HubTransportIntent::Sse,
                                &mut trace,
                                selected_target_compatibility_profile.as_deref(),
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
                            attach_stream_provider_status_if_applicable(
                                &mut failure,
                                provider_status,
                            );
                            fail_or_continue_relay!(selected, failure, response_processing_code);
                        }
                    };
                    let receipt =
                        crate::nodes::V3AttemptSuccessReceipt::from_buffered_terminal_attempt();
                    let (observability, snapshots) = settle_relay_attempt_success!(
                        receipt,
                        "json",
                        "relay_sse_to_json_closeout",
                        read_v3_runtime_finish_reason(&client_response),
                        extract_v3_runtime_usage_summary(&client_response),
                        provider_response_snapshot
                    );
                    return Ok(C::assemble_json_output(
                        client_response,
                        trace,
                        observability,
                        snapshots,
                    ));
                }
                let projected_sse = match C::project_sse(
                    request_id,
                    idle_guarded_stream,
                    provider_wire_protocol,
                    selected_target_compatibility_profile,
                    request_tool_thinking_enabled,
                    stream_observation.clone(),
                    client_include_usage,
                    <C::SseOutcome as super::relay_runtime_shared::V3RelaySseOutcome>::from_parts(
                        &provider_health,
                        &failure_session_scope,
                        selected_target_provider_id.clone(),
                        selected_target_interface_id.clone(),
                        selected_target_auth_alias.clone(),
                        selected_target_model_id.clone(),
                        true,
                        stream_observation.clone(),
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
                        attach_stream_provider_status_if_applicable(&mut failure, provider_status);
                        fail_or_continue_relay!(selected, failure);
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
                            if stream_observation
                                .take_codec_failure()
                                .map_err(V3RelayCoreError::Target)?
                            {
                                break Some(V3RelayAttemptCollectFailure::ProviderResponseBody(
                                    reason,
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
                    V3HubEntryProtocol::OpenAiImages => V3HubProviderWireProtocol::OpenAiImages,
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
                            finalize_relay_request(fsm_driver, request_id, true, Some(&failure));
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
                        attach_stream_provider_status_if_applicable(&mut failure, provider_status);
                        fail_or_continue_relay!(
                            selected,
                            failure,
                            response_processing_code,
                            timeout.observed(),
                            None
                        );
                    }
                };
                let attempt_success_receipt =
                    crate::nodes::V3AttemptSuccessReceipt::from_sealed_sse_attempt(&committed_sse);
                let (observability, snapshots) = settle_relay_attempt_success!(
                    attempt_success_receipt,
                    "sse",
                    "relay_json_closeout",
                    None,
                    stream_observation
                        .snapshot()
                        .ok()
                        .and_then(|snapshot| snapshot.usage),
                    None
                );
                // The response chain is recorded only once this attempt is
                // validated and committed. A discarded attempt must not claim
                // the client frame before the reselection trace.
                push_sse_response_chain_trace(&mut trace);
                return Ok(C::assemble_sse_output(
                    committed_sse,
                    trace,
                    observability,
                    stream_observation,
                    snapshots,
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
    let request_execution_control = super::relay_runtime_shared::relay_request_execution_control(
        manifest,
        server_id,
        initial_handoff.as_ref(),
    )
    .map_err(|error| (error, Vec::new()))?;
    let mut initial_handoff = initial_handoff;
    let mut failure_events: Vec<V3RuntimeProviderFailureObservation> = initial_handoff
        .as_mut()
        .map(|handoff| std::mem::take(&mut handoff.provider_failure_events))
        .unwrap_or_default();
    let mut carrier = V3RelayRefillCarrier {
        reasoning: Vec::new(),
        request_origin_kind: crate::operation_runner::V3RequestOriginKind::ClientEntry,
        restore_plan: None,
        active_keys: initial_handoff
            .as_ref()
            .and_then(|handoff| handoff.active_keys.clone())
            .or(active_keys),
        request_execution_control,
        accumulated_items: Vec::new(),
        accumulated_usage: None,
        round: None,
    };
    let (output, _) = execute_v3_relay_runtime_with_refill_carrier::<C, T>(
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
        &mut failure_events,
        &mut carrier,
        V3RelayExecutionOptions::default(),
        |_, _| {},
    )
    .await?;
    Ok((output, failure_events))
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn execute_v3_relay_runtime_with_refill_carrier<C, T>(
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
    mut initial_handoff: Option<crate::V3ResponsesProtocolRelayHandoff>,
    failure_events: &mut Vec<V3RuntimeProviderFailureObservation>,
    carrier: &mut V3RelayRefillCarrier,
    base_options: V3RelayExecutionOptions,
    mut on_continue: impl FnMut(&mut C::Output, usize),
) -> Result<(C::Output, usize), (V3RelayCoreError, Vec<V3RuntimeProviderFailureObservation>)>
where
    C: V3RelayProtocolCodec,
    T: ResponsesTransport,
{
    let max_refills =
        super::resp_chat_process_03_governed::v3_chat_process_refill_max_consecutive();
    let mut payload = initial_payload;
    let mut refill_state = crate::operation_runner::V3RefillChainState::InitialRound;
    let mut rounds = 0usize;
    loop {
        carrier.round = None;
        let mut round_options = base_options.clone();
        if rounds > 0 {
            round_options.route_policy_pending = None;
            round_options.observability_accumulator = None;
            round_options.invocation_source = Some(V3HubInvocationSource::Refill);
        }
        let mut output = Box::pin(execute_v3_relay_runtime_core_with_options::<C, T>(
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
            failure_events,
            carrier,
            round_options,
        ))
        .await
        .map_err(|error| (error, failure_events.clone()))?;
        let Some(round) = carrier.round.take() else {
            return Ok((output, rounds));
        };
        let continued = try_advance_chat_process_refill_round(
            C::ENTRY_PROTOCOL,
            request_id,
            &mut refill_state,
            round.facts.has_tool_calls,
            round.facts.has_source_summary,
            round.response_completed,
            max_refills,
            &carrier.request_execution_control,
            &mut payload,
            Some(&round.finalized_response),
            &mut carrier.accumulated_items,
            &mut carrier.accumulated_usage,
            &mut carrier.request_origin_kind,
        )
        .map_err(|error| {
            (
                V3RelayCoreError::StaticRegistry(error),
                failure_events.clone(),
            )
        })?;
        if !continued {
            return Ok((output, rounds));
        }
        carrier.reasoning.extend(round.reasoning);
        on_continue(&mut output, rounds);
        rounds += 1;
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn try_advance_chat_process_refill_round(
    entry_protocol: V3HubEntryProtocol,
    request_id: &str,
    refill_state: &mut crate::operation_runner::V3RefillChainState,
    has_tool_calls: bool,
    has_source_summary: bool,
    response_completed: bool,
    max_refills: u32,
    control: &crate::nodes::V3RequestExecutionControl,
    payload: &mut Value,
    finalized_response: Option<&Value>,
    accumulated_items: &mut Vec<Value>,
    accumulated_usage: &mut Option<V3RuntimeUsageSummary>,
    request_origin_kind: &mut crate::operation_runner::V3RequestOriginKind,
) -> Result<bool, String> {
    let has_client_tools =
        super::resp_chat_process_03_governed::v3_chat_process_request_has_client_tools(payload);
    let has_complete_nonempty_answer = response_completed
        && finalized_response.is_some_and(
            super::resp_chat_process_03_governed::v3_chat_process_response_has_complete_nonempty_answer,
        );
    let refill_plan = crate::operation_runner::evaluate_refill_round(
        *refill_state,
        &crate::operation_runner::V3RefillOpContext {
            has_tool_calls,
            has_source_summary,
            response_completed,
            deliver_immediately: false,
            has_client_tools,
            has_complete_nonempty_answer,
            refill_used: control.refill_used(),
            max_consecutive_refills: max_refills,
            has_finalized_response: finalized_response.is_some(),
            deadline_active: control.deadline_unix_ms().is_ok(),
        },
    );
    if !matches!(
        refill_plan,
        crate::operation_runner::V3RefillTransitionPlan::ContinueRefill { .. }
    ) {
        return Ok(false);
    }
    let Some(finalized) = finalized_response else {
        return Ok(false);
    };
    let Ok(next_payload) =
        super::resp_chat_process_03_governed::build_v3_chat_process_refill_continuation_request(
            entry_protocol,
            payload,
            finalized,
        )
    else {
        return Ok(false);
    };
    if !control.try_admit_refill(max_refills) {
        return Ok(false);
    }
    *refill_state = crate::operation_runner::apply_refill_transition(*refill_state, &refill_plan);
    control.begin_refill_execution();
    accumulated_items.extend(
        super::resp_chat_process_03_governed::collect_v3_chat_process_business_output_items(
            finalized,
        ),
    );
    super::resp_chat_process_03_governed::accumulate_v3_chat_process_refill_usage(
        accumulated_usage,
        super::responses_relay_runtime::extract_v3_runtime_usage_summary(finalized),
    );
    (*payload, *request_origin_kind) = crate::operation_runner::capture_refill_client_json(
        next_payload,
        request_id,
        control.refill_used(),
    )
    .map_err(|error| error.to_string())?;
    Ok(true)
}

fn attach_stream_provider_status_if_applicable(
    failure: &mut V3RelayProviderFailure,
    provider_status: u16,
) {
    let is_transport_code = |code: Option<&str>| {
        code.is_some_and(|code| {
            routecodex_v3_config::table_fsm::contains_key(RELAY_TRANSPORT_ERROR_CODES, code)
        }) || code == Some(routecodex_v3_error::V3_TRANSIENT_TRANSPORT_HANG_CODE)
    };
    let error_type = failure
        .error_shape
        .extract_error_type(&failure.client_response);
    let source_code = failure.attempt_source.as_ref().map(|s| s.code.as_str());
    let external_code = failure
        .attempt_source
        .as_ref()
        .and_then(|s| s.external_error.as_ref())
        .and_then(|e| e.code.as_deref());
    if !is_transport_code(error_type.as_deref())
        && !is_transport_code(source_code)
        && !is_transport_code(external_code)
    {
        failure.provider_status = Some(provider_status);
    }
}

#[cfg(test)]
#[path = "relay_runtime_core_tests.rs"]
mod tests;
