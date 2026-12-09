//! Responses Relay codec：把 Responses 协议差异收敛进共享 relay 骨架。
//!
//! 骨架持有生命周期（VR 重试 loop / provider 失败策略 / 终态），本文件只提供
//! Responses 的协议语义：入口规划、请求契约、JSON/SSE 响应侧投影与终态记账。
//! 所有协议独有处理仍调用各自原 owner，本文件不重新实现任何业务判定，也不接管
//! provider 失败投影语义（仍归 Responses 原 owner / 0007）。

use super::relay_runtime_core::{V3RelayProtocolCodec, V3RelayProtocolEntry, V3RelayRefillCarrier};
use super::responses_relay_json_hooks::{
    run_json_response_hooks_with_invocation_source, V3ResponsesRelayJsonResponseHookInput,
};
use super::*;

/// Responses 的 relay codec。零尺寸：状态全部由骨架持有。
pub(crate) struct V3ResponsesRelayCodec;

impl V3RelayProtocolCodec for V3ResponsesRelayCodec {
    type Output = V3ResponsesRelayRuntimeOutput;
    type SseOutcome = ();

    const ENTRY_PROTOCOL: V3HubEntryProtocol = V3HubEntryProtocol::Responses;
    const ENTRY_KIND: &'static str = "responses";
    const EXPECTED_PROVIDER_TYPE: Option<&'static str> = None;
    /// Responses 客户端 SSE 由完整 canonical 响应帧化而来（与 Anthropic 同形态），
    /// 不做逐帧状态机投影。
    const BUFFERED_SSE_RESPONSE: bool = true;

    fn wire_protocol(
        selected: &routecodex_v3_target::V3TargetCandidate,
    ) -> Result<V3HubProviderWireProtocol, V3RelayCoreError> {
        super::provider_wire_protocol_for_selected_candidate(selected)
            .map_err(V3RelayCoreError::Target)
    }

    /// Responses 响应侧投影（Resp03 源请求证据）读治理后 canonical 请求，
    /// 与既有实现一致：metadata 等客户端扩展字段从这里回显。
    fn provider_semantic_body<'a>(
        request_outcome: &'a V3HubRelayRequestOutcome,
    ) -> Option<&'a Value> {
        Some(request_outcome.payload_arc())
    }

    fn request_hook_profile(
        manifest: &V3Config05ManifestPublished,
        server_id: &str,
        _payload: &Value,
    ) -> Result<V3HubRequestHookProfile, V3RelayCoreError> {
        Ok(super::responses_relay_request_hook_profile(
            manifest, server_id,
        ))
    }

    fn provider_http_failure(
        status: u16,
        body: &[u8],
        provider_id: &str,
    ) -> super::relay_runtime_shared::V3RelayProviderFailure {
        // 错误 body 形状由 Responses 原 owner 解码，骨架共享构造只消费通用字段。
        crate::hub_v1::relay_runtime_shared::provider_http_failure(status, body, provider_id)
    }

    /// Responses 的 body-read 失败（HTTP 200 + 截断响应体）保留原 owner 的
    /// transport 类别码：共享骨架只给出通用 `provider_error`，会让这类真实
    /// 传输失败落进 provider health 冷却，而基线语义是按请求局部失败处理。
    /// 只改这一处类别码；status、terminal disposition 与其它 typed 字段原样保留。
    fn provider_transport_failure(
        error: V3ProviderError,
        provider_id: &str,
    ) -> super::relay_runtime_shared::V3RelayProviderFailure {
        // 传输失败形状仍归 Responses 原 owner：598/599 通道、typed attempt
        // source 与「是否留给 Error05 策略投影」都由它决定，共享骨架只搬运。
        relay_failure_from_responses_failure(
            super::responses_relay_failures::provider_runtime_failure(error, provider_id, None),
        )
    }

    fn model_from_endpoint_path(_endpoint_path: &str) -> Result<String, V3RelayCoreError> {
        // Responses 客户端把 model 放在 payload 内，路径不携带模型标识。
        Ok(String::new())
    }

    /// 请求侧 compat 失败：分类与 typed Error01 source 仍归 Responses 原 owner
    /// （`provider_request_relay_failure` 依 `V3ProviderCompatError::classification`
    /// 决定 attempt_source 是否存在，进而决定 598 / 502）；本函数只把原 owner 的
    /// 结论搬成骨架失败形状，不做二次判定。
    fn request_compat_failure(
        error: V3ProviderCompatError,
    ) -> Option<super::relay_runtime_shared::V3RelayProviderFailure> {
        // `ProviderCompat` 分支恒返回 Ok；provider 身份由骨架 selected 补，不在
        // codec 侧复制。
        let failure = provider_request_relay_failure(
            V3ResponsesRelayRuntimeError::ProviderCompat(error),
            "none",
            None,
        )
        .ok()?;
        let mut out = super::relay_runtime_shared::provider_request_failure(
            failure.source_stage,
            "provider_request_compat_error",
            &failure.policy_error_message,
        );
        // 原 owner 决定的错误类型可能是 typed source code（载荷非法 / 边界违规），
        // 逐字保留，不改写成通用类别。
        out.client_response["error"]["code"] = Value::String(failure.policy_error_type);
        out.status = failure.status;
        out.provider_status = failure.provider_status;
        out.attempt_source = failure.attempt_source;
        out.error_operator_fault = failure.error_operator_fault;
        Some(out)
    }

    fn validate_client_payload(_payload: &Value) -> Result<(), V3RelayCoreError> {
        Ok(())
    }

    fn entry_allowed_execution_modes(
        manifest: &V3Config05ManifestPublished,
        server_id: &str,
    ) -> Result<Option<Vec<String>>, V3RelayCoreError> {
        // 服务器声明什么就规划什么：这正是 Responses 原 inner 的
        // `DirectEntry { allowed_modes }` 语义，也是 SameProtocolDirect 可达的前提。
        super::responses_relay_failures::allowed_execution_modes_for_relay_server(
            manifest, server_id,
        )
        .map(Some)
        .map_err(map_responses_core_error)
    }

    fn protocol_direct_handoff(
        protocol_decision: &crate::nodes::V3Execution11ProtocolDecision,
        original_client_payload: &Value,
        expanded: &routecodex_v3_target::V3Target09CandidateSetExpanded,
        request_execution_control: &crate::nodes::V3RequestExecutionControl,
        _entry: Option<&V3RelayProtocolEntry>,
        attempt: &super::relay_runtime_core::V3RelayHandoffAttemptState<'_>,
    ) -> Option<Self::Output> {
        if !matches!(
            protocol_decision.mode,
            crate::nodes::V3Execution11ProtocolDecisionMode::SameProtocolDirect
        ) {
            return None;
        }
        // Relay 侧不发送 provider：把候选原样交回 Direct，由 Direct 继续执行。
        // 交接轨迹是本轮真实执行轨迹，接收方据此继续同一份节点序列。
        let mut handoff_trace = attempt.trace.to_vec();
        // 候选键计算沿用 Responses 原 owner；失败不应吞掉整条 handoff，
        // 因此退化为空键集并保留真实 handoff 交付。
        let protocol_candidate_keys = crate::kernel::protocol_candidate_keys_for_decision_mode(
            expanded,
            "responses",
            &["relay".to_string(), "direct".to_string()],
            protocol_decision.mode,
        )
        .unwrap_or_default();
        Some(V3ResponsesRelayRuntimeOutput {
            status: 200,
            terminal_disposition: None,
            client_body: V3ResponsesRelayClientBody::Json(serde_json::json!({})),
            node_trace: handoff_trace.clone(),
            error_chain: None,
            observability: None,
            diagnostic_source: None,
            diagnostic_cause: None,
            stream_observation: None,
            finalized_response: None,
            provider_snapshots: None,
            protocol_direct_handoff: Some(V3ResponsesProtocolDirectHandoff {
                request_payload: original_client_payload.clone(),
                // 续杯轮次交接时必须把本轮真实请求一起移交，接收方才能继续同一
                // 轮续杯；客户端首轮没有额外请求，保持 `None`。
                refill_request: (attempt.request_origin_kind
                    == crate::operation_runner::V3RequestOriginKind::InternalFollowup)
                    .then(|| (attempt.current_payload.clone(), attempt.request_origin_kind)),
                plan: V3ResponsesProtocolExecutionPlan {
                    refill_prefix: Default::default(),
                    request_origin_kind: attempt.request_origin_kind,
                    native_ingress: None,
                    decision: protocol_decision.clone(),
                    node_trace: handoff_trace,
                    expanded: expanded.clone(),
                    protocol_candidate_keys,
                    // 本请求已经真实失败的候选随交接一起移交：Direct 不得重发
                    // 同一批 provider 身份。
                    request_local_excluded_candidates: attempt.failures.clone(),
                    request_local_busy_candidates: attempt.busy_candidates.clone(),
                    _route_policy_pending: None,
                    _route_policy_scope: None,
                },
                route_policy_pending: None,
                route_policy_scope: None,
                node_trace: attempt.trace.to_vec(),
                provider_failure_events: attempt.provider_failure_events.to_vec(),
                observability_accumulator:
                    crate::runtime_timing::V3RuntimeObservabilityAccumulator::start(),
                request_execution_control: request_execution_control.clone(),
            }),
            request_execution_control: Some(request_execution_control.clone()),
        })
    }

    fn project_json_response(
        request_id: &str,
        session_id: &str,
        provider_value: Value,
        provider_wire_protocol: V3HubProviderWireProtocol,
        _chat_request: &Value,
        transport_intent: V3HubTransportIntent,
        trace: &mut Vec<&'static str>,
        compatibility_profile: Option<&str>,
        retain_response_cipher: bool,
        tool_thinking_enabled: bool,
        _expected_model_id: &str,
        namespace_registry: &provider_compat_core::namespace_tools::NamespaceToolIdentityRegistry,
        refill: &mut V3RelayRefillCarrier,
    ) -> Result<Value, V3RelayCoreError> {
        let default_entry = super::relay_runtime_core::V3RelayProtocolEntry::default();
        let entry = refill.entry.as_ref().unwrap_or(&default_entry);
        let semantic_body = entry.provider_semantic_body.clone().unwrap_or(Value::Null);
        // Anthropic wire 的 provider 响应先逆投影为 Responses 形状，再走同一治理。
        let (hook_value, hook_protocol) = if provider_wire_protocol
            == V3HubProviderWireProtocol::Anthropic
        {
            // Anthropic provider 响应逆投影需要请求侧上下文（metadata /
            // 自定义工具身份等），与会话内其它 Anthropic 响应共用同一构造入口。
            let projection_context =
                V3AnthropicResponsesProjectionContext::from_chat_canonical_request(&semantic_body)
                    .map_err(|error| {
                        response_projection_core_error(
                            V3ResponsesRelayRuntimeError::ProviderResponseProjection(
                                error.to_string(),
                            ),
                            request_id,
                            entry,
                        )
                    })?
                    .with_projection_drop_context(
                        entry.attempt_drop_context.clone().unwrap_or_default(),
                    );
            let converted = super::project_v3_anthropic_message_as_responses_response_with_context(
                &provider_value,
                &projection_context.with_native_search_blocks(),
            )
            .map_err(|error| {
                response_projection_core_error(
                    V3ResponsesRelayRuntimeError::ProviderResponseProjection(error.to_string()),
                    request_id,
                    entry,
                )
            })?;
            (converted, V3HubProviderWireProtocol::Responses)
        } else {
            (provider_value, provider_wire_protocol)
        };
        let tool_thinking_turn_context = V3ToolThinkingTurnContext::default();
        let (mut finalized, facts) = run_json_response_hooks_with_invocation_source(
            V3ResponsesRelayJsonResponseHookInput {
                session_id,
                request_id,
                provider_value: &hook_value,
                provider_semantic_body: &semantic_body,
                manifest: entry
                    .manifest_for_response_hooks
                    .as_ref()
                    .expect("Relay entry must carry the manifest for Responses response hooks"),
                server_id: &entry.server_id_for_response_hooks,
                provider_protocol: hook_protocol,
                source_provider_protocol: provider_wire_protocol,
                namespace_registry,
                provider_response_transport_intent: V3HubTransportIntent::Json,
                client_transport_intent: transport_intent,
                compatibility_profile,
                opencode_zen_tcm_bridge: None,
                restore_plan: refill.restore_plan.as_ref(),
                custom_tool_function_binding: entry.custom_tool_function_binding.as_ref(),
                retain_response_cipher,
                tool_thinking_enabled,
                tool_thinking_turn_context: &tool_thinking_turn_context,
            },
            V3HubInvocationSource::Client,
            trace,
        )
        .map_err(map_responses_core_error)?;
        super::materialize_v3_runtime_input_usage_estimate_from_request(
            &mut finalized,
            &semantic_body,
        );
        // 本轮事实与治理后 canonical payload 发布给共享续杯策略：生命周期判定
        // 只有一处实现，Responses 不再持有第二套续杯信号。发布的是本轮自身结果，
        // 前几轮业务项由累积状态单独持有，否则续杯会把同一批 items 重复收集。
        let round_local = finalized.clone();
        let response_completed =
            super::read_v3_runtime_response_status(&round_local).as_deref() == Some("completed");
        refill.round = Some(super::relay_runtime_core::V3RelayChatProcessRound {
            facts,
            response_completed,
            finalized_response: round_local,
        });
        // 交付体本身承载全部轮次：前几轮业务项与 usage 在这里并入末轮结果。
        super::resp_chat_process_03_governed::apply_v3_chat_process_refill_accumulation(
            &mut finalized,
            &refill.accumulated_items,
            refill.accumulated_usage.as_ref(),
        );
        Ok(finalized)
    }

    fn build_sse_outcome(
        _: &V3ProviderFailureRuntimeHealth,
        _: &V3ProviderFailureSessionScope,
        _: String,
        _: String,
        _: String,
        _: String,
        _: bool,
    ) {
    }

    fn project_sse(
        _: &str,
        _: routecodex_v3_provider_responses::V3ProviderSseStream,
        _: V3HubProviderWireProtocol,
        _: Option<String>,
        _: bool,
        _: bool,
        _: V3RuntimeStreamObservation,
        _: bool,
        _: (),
    ) -> Result<super::relay_runtime_shared::V3RelayProjectedSseStream, V3RelayCoreError> {
        Err(V3RelayCoreError::Target(
            "Responses Relay uses buffered SSE closeout".to_string(),
        ))
    }

    fn project_buffered_sse_response<'a>(
        request_id: &'a str,
        chunks: Vec<Vec<u8>>,
        provider_wire_protocol: V3HubProviderWireProtocol,
        transport_intent: V3HubTransportIntent,
        compatibility_profile: Option<&'a str>,
        tool_thinking_enabled: bool,
        attempt_drop_context: &'a crate::projection_drop_log::V3ProjectionDropContext,
        trace: &'a mut Vec<&'static str>,
        refill: &'a mut V3RelayRefillCarrier,
    ) -> super::relay_runtime_core::V3RelayBufferedSseFuture<'a> {
        Box::pin(async move {
            let default_entry = super::relay_runtime_core::V3RelayProtocolEntry::default();
            let entry = refill.entry.as_ref().unwrap_or(&default_entry);
            let semantic_body = entry.provider_semantic_body.clone().unwrap_or(Value::Null);
            let observation = V3RuntimeStreamObservation::default()
                .with_projection_drop_context(attempt_drop_context.clone());
            let stream = super::relay_runtime_core::buffered_sse_chunks_stream(chunks);
            let provider_value = if provider_wire_protocol == V3HubProviderWireProtocol::Anthropic {
                let projection_context =
                    V3AnthropicResponsesProjectionContext::from_chat_canonical_request(&semantic_body)
                        .map_err(|error| {
                            response_projection_core_error(
                                V3ResponsesRelayRuntimeError::ProviderResponseProjection(
                                    error.to_string(),
                                ),
                                request_id,
                                entry,
                            )
                        })?
                        .with_projection_drop_context(attempt_drop_context.clone());
                super::responses_relay_runtime::build_v3_hub_resp_inbound_02_from_provider_stream_events_for_protocol_with_context(
                    provider_wire_protocol,
                    stream,
                    &observation,
                    &projection_context,
                )
                .await
            } else {
                super::materialize_v3_provider_sse_as_canonical_response_with_observation(
                    V3HubEntryProtocol::Responses,
                    provider_wire_protocol,
                    stream,
                    &observation,
                )
                .await
            }
            .map_err(|error| {
                match super::provider_response_stream_relay_failure(error, request_id, "", None)
                {
                    Ok(failure) => {
                        let code = failure.response_processing_code;
                        V3RelayCoreError::BufferedResponseFailure(Box::new(
                            super::relay_runtime_shared::V3RelayBufferedResponseFailure {
                                failure: relay_failure_from_responses_failure(failure),
                                response_processing_code: code,
                            },
                        ))
                    }
                    // 原 owner 无法分类时保留原始错误文本，不伪造失败形状。
                    Err(error) => V3RelayCoreError::Target(error.to_string()),
                }
            })?;
            let tool_thinking_turn_context = V3ToolThinkingTurnContext::default();
            let (mut finalized, facts) = run_json_response_hooks_with_invocation_source(
                V3ResponsesRelayJsonResponseHookInput {
                    session_id: &entry.session_id_for_response_hooks,
                    request_id,
                    provider_value: &provider_value,
                    provider_semantic_body: &semantic_body,
                    manifest: entry
                        .manifest_for_response_hooks
                        .as_ref()
                        .expect("Relay entry must carry the manifest for Responses response hooks"),
                    server_id: &entry.server_id_for_response_hooks,
                    // Anthropic SSE is materialized as Responses; keep its upstream identity.
                    provider_protocol: if provider_wire_protocol
                        == V3HubProviderWireProtocol::Anthropic
                    {
                        V3HubProviderWireProtocol::Responses
                    } else {
                        provider_wire_protocol
                    },
                    source_provider_protocol: provider_wire_protocol,
                    namespace_registry: &entry.namespace_registry_for_response_hooks,
                    // The provider really returned an SSE body; the client
                    // transport intent is carried separately by the shared graph.
                    provider_response_transport_intent: V3HubTransportIntent::Sse,
                    compatibility_profile,
                    opencode_zen_tcm_bridge: None,
                    restore_plan: refill.restore_plan.as_ref(),
                    custom_tool_function_binding: entry.custom_tool_function_binding.as_ref(),
                    retain_response_cipher: false,
                    tool_thinking_enabled,
                    tool_thinking_turn_context: &tool_thinking_turn_context,
                    client_transport_intent: transport_intent,
                },
                V3HubInvocationSource::Client,
                trace,
            )
            .map_err(map_responses_core_error)?;
            super::materialize_v3_runtime_input_usage_estimate_from_request(
                &mut finalized,
                &semantic_body,
            );
            let round_local = finalized.clone();
            let response_completed = super::read_v3_runtime_response_status(&round_local)
                .as_deref()
                == Some("completed");
            refill.round = Some(super::relay_runtime_core::V3RelayChatProcessRound {
                facts,
                response_completed,
                finalized_response: round_local,
            });
            super::resp_chat_process_03_governed::apply_v3_chat_process_refill_accumulation(
                &mut finalized,
                &refill.accumulated_items,
                refill.accumulated_usage.as_ref(),
            );
            Ok((finalized, observation))
        })
    }

    fn buffered_sse_closeout_failure<'a>(
        error: V3RelayCoreError,
        _chunks: Vec<Vec<u8>>,
        request_id: &'a str,
        provider_id: &'a str,
        _provider_wire_protocol: V3HubProviderWireProtocol,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<
                    Output = (
                        super::relay_runtime_shared::V3RelayProviderFailure,
                        Option<routecodex_v3_error::V3InternalErrorCode>,
                    ),
                > + Send
                + 'a,
        >,
    > {
        Box::pin(async move {
            // Provider 已真实返回 HTTP 200 与事件流；失败分类已由 Responses 原 owner
            // 完成（SSE framing / event codec / projection 各自的既有 502 语义）。
            // 这里只交付原 owner 的结论，不再二次判定。
            if let V3RelayCoreError::BufferedResponseFailure(error) = error {
                // The generic failure carries the protocol owner's projection; the
                // selected provider identity is attached by the skeleton.
                return (error.failure, error.response_processing_code);
            }
            super::relay_runtime_shared::provider_response_governance_failure(
                error,
                request_id,
                provider_id,
            )
        })
    }

    fn frame_buffered_response(
        client_response: Value,
        transport_intent: V3HubTransportIntent,
        attempt_budget: &crate::nodes::V3AttemptBudget,
    ) -> Result<
        (
            Value,
            Option<super::relay_runtime_shared::V3RelayCommittedSseStream>,
        ),
        V3RelayCoreError,
    > {
        if transport_intent == V3HubTransportIntent::Sse {
            super::responses_relay_runtime::build_v3_server_resp_outbound_06_sse_transport_frames_from_resp05_with_budget(
                client_response,
                attempt_budget.clone(),
            )
            .map(|stream| (Value::Null, Some(stream)))
            .map_err(V3RelayCoreError::ExecutionControlResponse)
        } else {
            Ok((client_response, None))
        }
    }

    fn finalize_buffered_output(
        mut output: V3ResponsesRelayRuntimeOutput,
        stream: Option<super::relay_runtime_shared::V3RelayCommittedSseStream>,
        stream_observation: Option<V3RuntimeStreamObservation>,
    ) -> V3ResponsesRelayRuntimeOutput {
        if let Some(observation) = stream_observation {
            output.stream_observation = Some(observation);
        }
        if let Some(stream) = stream {
            output.client_body = V3ResponsesRelayClientBody::Sse(stream);
        }
        output
    }

    fn assemble_json_output(
        client_response: Value,
        trace: Vec<&'static str>,
        observability: V3RuntimeObservability,
        provider_snapshots: V3RelayProviderSnapshots,
    ) -> V3ResponsesRelayRuntimeOutput {
        V3ResponsesRelayRuntimeOutput {
            status: 200,
            terminal_disposition: None,
            client_body: V3ResponsesRelayClientBody::Json(client_response.clone()),
            node_trace: trace,
            error_chain: None,
            observability: Some(observability),
            diagnostic_source: None,
            diagnostic_cause: None,
            stream_observation: None,
            finalized_response: Some(client_response),
            provider_snapshots: Some(V3ResponsesRelayProviderSnapshots {
                provider_request: provider_snapshots.provider_request,
                provider_response: provider_snapshots.provider_response,
            }),
            protocol_direct_handoff: None,
            request_execution_control: None,
        }
    }

    fn assemble_sse_output(
        _: super::relay_runtime_shared::V3RelayCommittedSseStream,
        trace: Vec<&'static str>,
        _: V3RuntimeObservability,
        _: V3RuntimeStreamObservation,
        _: V3RelayProviderSnapshots,
    ) -> V3ResponsesRelayRuntimeOutput {
        // Responses 客户端 SSE 只经缓冲式收口；走到这里说明协议接线被破坏。
        super::responses_relay_failures::error_output(
            super::relay_runtime_shared::provider_request_failure(
                "V3ResponsesRelayCodec",
                "unexpected_streaming_sse",
                "Responses Relay requires buffered SSE closeout",
            )
            .attempt_source
            .expect("request failure carries a typed Error01 source"),
            599,
            "none",
            trace,
            None,
            0,
        )
    }

    /// 失败交付：把骨架已备好的 provider 失败事件与失败尝试次数挂到
    /// observability 侧信道。只补容器与事件，不推断 provider 身份或健康结论。
    fn attach_failure_observability(
        output: &mut V3ResponsesRelayRuntimeOutput,
        provider_failure_events: &[V3RuntimeProviderFailureObservation],
        selected: Option<&routecodex_v3_target::V3Target10ConcreteProviderSelected>,
    ) {
        if output.error_chain.is_none() {
            return;
        }
        let entry_observability = selected.map(|selected| {
            super::relay_runtime_shared::build_v3_relay_observability("responses", selected, "json")
        });
        let observability = output
            .observability
            .get_or_insert_with(V3RuntimeObservability::default);
        // 失败出口只认骨架每轮已选定的身份：已存在的 provider_id 说明上游已经
        // 记下真实身份，不再覆盖；provider status / 事件 / 计时 / 健康结论保持原值。
        if observability.provider_id.is_none() {
            if let Some(entry_observability) = entry_observability {
                observability.provider_id = entry_observability.provider_id;
                observability.provider_key = entry_observability.provider_key;
                // 尝试次数同样是选中目标上的事实；失败出口没有自己的计数来源，
                // 缺席时沿用同一身份投影，不覆盖已写入的真实计数。
                observability.attempts = entry_observability.attempts;
            }
        }
        if observability.provider_failure_events.is_empty() {
            observability.provider_failure_events = provider_failure_events.to_vec();
        }
    }

    fn take_refill_round_evidence(
        output: &mut V3ResponsesRelayRuntimeOutput,
    ) -> super::relay_runtime_core::V3RelayRefillRoundEvidence {
        let attempts = output
            .observability
            .as_ref()
            .and_then(|observability| observability.attempts);
        let failures = match output.protocol_direct_handoff.as_mut() {
            Some(handoff) => std::mem::take(&mut handoff.provider_failure_events),
            None => output
                .observability
                .as_mut()
                .map(|observability| std::mem::take(&mut observability.provider_failure_events))
                .unwrap_or_default(),
        };
        super::relay_runtime_core::V3RelayRefillRoundEvidence {
            trace: std::mem::take(&mut output.node_trace),
            attempts,
            failures,
        }
    }

    fn attach_refill_prefix(
        output: &mut V3ResponsesRelayRuntimeOutput,
        items: &[Value],
        usage: Option<&V3RuntimeUsageSummary>,
    ) {
        if let Some(handoff) = output.protocol_direct_handoff.as_mut() {
            handoff.plan.refill_prefix = crate::kernel::V3ResponsesRefillPrefix {
                items: items.to_vec(),
                usage: usage.cloned(),
            };
        }
    }

    /// 续杯交付：把前几轮关闭证据按发生顺序接在末轮之前，并把失败身份与
    /// 尝试次数写回同一侧信道。业务载荷不参与，只有 observability 与节点轨迹。
    fn attach_refill_observability(
        output: &mut V3ResponsesRelayRuntimeOutput,
        prior_trace: &[&'static str],
        prior_attempts: Option<usize>,
        prior_failures: &[V3RuntimeProviderFailureObservation],
    ) {
        let mut trace = prior_trace.to_vec();
        trace.append(&mut output.node_trace);
        output.node_trace = trace;
        if prior_failures.is_empty() && prior_attempts.is_none() {
            return;
        }
        let events = match output.protocol_direct_handoff.as_mut() {
            Some(handoff) => &mut handoff.provider_failure_events,
            None => {
                &mut output
                    .observability
                    .get_or_insert_with(V3RuntimeObservability::default)
                    .provider_failure_events
            }
        };
        let mut merged = prior_failures.to_vec();
        merged.append(events);
        *events = merged;
        // 前几轮 attempts 与末轮 attempts 属于同一请求的不同执行：总数是两者
        // 之和，覆盖会让最终交付只保留其中一侧。
        if let Some(prior) = prior_attempts {
            let current = output
                .observability
                .as_ref()
                .and_then(|observability| observability.attempts)
                .unwrap_or(0);
            let total = prior.saturating_add(current);
            let observability = output
                .observability
                .get_or_insert_with(V3RuntimeObservability::default);
            observability.attempts = Some(total);
        }
    }

    fn assemble_failure_output(
        failure: super::relay_runtime_shared::V3RelayProviderFailure,
        trace: Vec<&'static str>,
        provider_failure_events: Vec<V3RuntimeProviderFailureObservation>,
    ) -> V3ResponsesRelayRuntimeOutput {
        // 投影本身仍归 Responses 原 owner；这里只把骨架已备好的终端投影交出去。
        let mut responses_failure = relay_failure_as_responses_failure(failure);
        // 失败交付同样携带 typed observability 侧信道：骨架已备好的失败事件
        // 经 Responses 原 owner 挂上；selected 派生字段由骨架的交付接缝补齐。
        responses_failure
            .observability
            .get_or_insert_with(V3RuntimeObservability::default);
        super::responses_relay_failures::provider_failure_output(
            super::responses_relay_runtime::attach_v3_provider_failure_events_to_failure(
                responses_failure,
                &provider_failure_events,
            ),
            trace,
            0,
        )
    }

    fn json_projection_failure(
        error: V3RelayCoreError,
        request_id: &str,
        provider_id: &str,
    ) -> (
        super::relay_runtime_shared::V3RelayProviderFailure,
        Option<routecodex_v3_error::V3InternalErrorCode>,
    ) {
        if let V3RelayCoreError::BufferedResponseFailure(error) = error {
            return (error.failure, error.response_processing_code);
        }
        super::relay_runtime_shared::provider_response_governance_failure(
            error,
            request_id,
            provider_id,
        )
    }

    fn finalize_attempt(
        provider_health: &V3ProviderFailureRuntimeHealth,
        failure_session_scope: &V3ProviderFailureSessionScope,
        finalized_response: &Value,
        receipt: &crate::nodes::V3AttemptSuccessReceipt,
        entry: Option<&V3RelayProtocolEntry>,
    ) {
        // compaction 完成后的 turn-limit 清理：判据仍是 Responses 原判据。
        if let Some(generation) = entry.and_then(|entry| entry.compact_generation) {
            if super::v3_responses_compact_summary_completed(finalized_response) {
                provider_health.clear_turn_limits_after_compaction(
                    failure_session_scope,
                    generation,
                    receipt,
                );
            }
        }
    }
}

// The existing Responses failure owner classifies response projection failures.
// Both JSON and buffered SSE carry its result through the same typed core error.
fn response_projection_core_error(
    error: V3ResponsesRelayRuntimeError,
    request_id: &str,
    entry: &V3RelayProtocolEntry,
) -> V3RelayCoreError {
    let selected = entry.selected_for_observability.as_ref();
    let provider_id = selected
        .map(|selected| selected.candidate.provider_id.as_str())
        .unwrap_or("");
    let observability = selected.map(|selected| {
        super::relay_runtime_shared::build_v3_relay_observability("responses", selected, "json")
    });
    match super::provider_response_stream_relay_failure(
        error,
        request_id,
        provider_id,
        observability,
    ) {
        Ok(failure) => {
            let response_processing_code = failure.response_processing_code;
            V3RelayCoreError::BufferedResponseFailure(Box::new(
                super::relay_runtime_shared::V3RelayBufferedResponseFailure {
                    failure: relay_failure_from_responses_failure(failure),
                    response_processing_code,
                },
            ))
        }
        Err(error) => map_responses_core_error(error),
    }
}

fn map_responses_core_error(error: V3ResponsesRelayRuntimeError) -> V3RelayCoreError {
    match error {
        V3ResponsesRelayRuntimeError::Response(governance) => {
            V3RelayCoreError::ResponseGovernance(governance)
        }
        other => V3RelayCoreError::Target(other.to_string()),
    }
}

/// 骨架失败 → Responses 失败的纯字段搬运。
///
/// 只搬移骨架已备好的事实，不做重新分类：策略匹配与投影语义仍归 Responses 原
/// owner，本函数不参与任何判定。
/// Responses 失败 → 骨架失败（closeout 专用：保留原 owner 决定的 status 与
/// client 投影，不重新分类）。
fn relay_failure_from_responses_failure(
    failure: V3ResponsesRelayProviderFailure,
) -> super::relay_runtime_shared::V3RelayProviderFailure {
    // 共享骨架只搬运 Responses 原 owner 已完成的失败判定；typed 字段逐项保留，
    // 不能退回通用 `provider_request_failure` 形状。
    super::relay_runtime_shared::V3RelayProviderFailure {
        status: failure.status,
        provider_status: failure.provider_status,
        provider_body_read_failure: failure.provider_body_read_failure,
        client_response: serde_json::json!({
            "error": {
                "code": failure.policy_error_type,
                "message": failure.policy_error_message,
            }
        }),
        source_stage: failure.source_stage,
        attempt_source: failure.attempt_source,
        terminal_projection: failure.terminal_projection,
        terminal_disposition: failure.terminal_disposition,
        error_operator_fault: failure.error_operator_fault,
        failed_attempt_evidence: failure.failed_attempt_evidence,
        error_type_fn: super::relay_runtime_shared::extract_error_code_style,
        error_message_fn: super::relay_runtime_shared::extract_message_code_style,
    }
}

fn relay_failure_as_responses_failure(
    failure: super::relay_runtime_shared::V3RelayProviderFailure,
) -> V3ResponsesRelayProviderFailure {
    V3ResponsesRelayProviderFailure {
        status: failure.status,
        provider_status: failure.provider_status,
        provider_body_read_failure: failure.provider_body_read_failure,
        policy_error_type: (failure.error_type_fn)(&failure.client_response).unwrap_or_default(),
        policy_error_message: (failure.error_message_fn)(&failure.client_response),
        provider_id: "none".to_string(),
        source_stage: failure.source_stage,
        observability: None,
        terminal_projection: failure.terminal_projection,
        terminal_disposition: failure.terminal_disposition,
        error_operator_fault: failure.error_operator_fault,
        failed_attempt_evidence: failure.failed_attempt_evidence,
        matched_policy: None,
        response_processing_code: None,
        attempt_source: failure.attempt_source,
    }
}
