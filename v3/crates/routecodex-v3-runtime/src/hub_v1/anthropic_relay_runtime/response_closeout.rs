use super::*;

pub(super) async fn closeout_anthropic_relay_sse_response<F>(
    resp01: V3ProviderRespInbound01Raw,
    request_id: &str,
    response_hook_profile: &V3HubRelayResponseHookProfile,
    projection_drop_context: &crate::projection_drop_log::V3ProjectionDropContext,
    trace: &mut Vec<&'static str>,
    refill: Option<&mut crate::hub_v1::relay_runtime_core::V3RelayRefillCarrier>,
    project_client_response: F,
) -> Result<(Value, V3RuntimeStreamObservation), V3AnthropicRelayRuntimeError>
where
    F: FnOnce(&Value) -> Result<Value, V3AnthropicRelayRuntimeError> + Send + 'static,
{
    trace.push("V3ProviderRespInbound01Raw");
    let drop_observation = V3RuntimeStreamObservation::default()
        .with_projection_drop_context(projection_drop_context.clone());
    let compat =
        build_provider_resp_compat_02_from_v3_provider_resp_inbound_01_sse_with_observation(
            resp01,
            &drop_observation,
        )
        .await?;
    trace.push("ProviderRespCompat02ProviderCompat");
    let resp02 =
        build_v3_hub_resp_inbound_02_from_provider_resp_compat_02_with_chat_request_and_request_id(
            compat,
            None,
            Some(request_id),
        )
        .map_err(V3AnthropicRelayRuntimeError::Target)?;
    trace.push("V3HubRespInbound02Normalized");
    closeout_anthropic_relay_normalized_response(
        resp02,
        request_id,
        response_hook_profile,
        trace,
        refill,
        project_client_response,
    )
}

pub(super) fn closeout_anthropic_relay_response<F>(
    resp01: V3ProviderRespInbound01Raw,
    request_id: &str,
    response_hook_profile: &V3HubRelayResponseHookProfile,
    trace: &mut Vec<&'static str>,
    refill: Option<&mut crate::hub_v1::relay_runtime_core::V3RelayRefillCarrier>,
    project_client_response: F,
) -> Result<(Value, V3RuntimeStreamObservation), V3AnthropicRelayRuntimeError>
where
    F: FnOnce(&Value) -> Result<Value, V3AnthropicRelayRuntimeError> + Send + 'static,
{
    trace.push("V3ProviderRespInbound01Raw");
    run_anthropic_response_graph(
        AnthropicResponseGraphInput::Raw(resp01),
        request_id,
        response_hook_profile,
        trace,
        refill,
        project_client_response,
    )
}

fn closeout_anthropic_relay_normalized_response<F>(
    resp02: V3HubRespInbound02Normalized,
    request_id: &str,
    response_hook_profile: &V3HubRelayResponseHookProfile,
    trace: &mut Vec<&'static str>,
    refill: Option<&mut crate::hub_v1::relay_runtime_core::V3RelayRefillCarrier>,
    project_client_response: F,
) -> Result<(Value, V3RuntimeStreamObservation), V3AnthropicRelayRuntimeError>
where
    F: FnOnce(&Value) -> Result<Value, V3AnthropicRelayRuntimeError> + Send + 'static,
{
    run_anthropic_response_graph(
        AnthropicResponseGraphInput::Normalized(resp02),
        request_id,
        response_hook_profile,
        trace,
        refill,
        project_client_response,
    )
}

enum AnthropicResponseGraphInput {
    Raw(V3ProviderRespInbound01Raw),
    Normalized(V3HubRespInbound02Normalized),
}

fn run_anthropic_response_graph<F>(
    input: AnthropicResponseGraphInput,
    request_id: &str,
    response_hook_profile: &V3HubRelayResponseHookProfile,
    trace: &mut Vec<&'static str>,
    refill: Option<&mut crate::hub_v1::relay_runtime_core::V3RelayRefillCarrier>,
    project_client_response: F,
) -> Result<(Value, V3RuntimeStreamObservation), V3AnthropicRelayRuntimeError>
where
    F: FnOnce(&Value) -> Result<Value, V3AnthropicRelayRuntimeError> + Send + 'static,
{
    struct State<F> {
        request_id: String,
        response_hook_profile: V3HubRelayResponseHookProfile,
        hooks: crate::hub_v1::resp_chat_process_03_governed::V3HubRelayResponseHookRegistry,
        resp01: Option<V3ProviderRespInbound01Raw>,
        compat: Option<ProviderRespCompat02ProviderCompat>,
        resp02: Option<V3HubRespInbound02Normalized>,
        resp03: Option<V3HubRespChatProcess03Governed>,
        resp05: Option<V3HubRespOutbound05ClientSemantic>,
        has_refill: bool,
        accumulated_items: Option<Vec<Value>>,
        accumulated_usage: Option<crate::V3RuntimeUsageSummary>,
        refill_round: Option<crate::hub_v1::relay_runtime_core::V3RelayChatProcessRound>,
        has_source_summary: bool,
        source_terminal_completed: bool,
        project_client_response: Option<F>,
        trace: Vec<&'static str>,
        typed_error: Option<V3AnthropicRelayRuntimeError>,
    }

    let initial_payload = match &input {
        AnthropicResponseGraphInput::Raw(r) => r.payload.0.as_ref().clone(),
        AnthropicResponseGraphInput::Normalized(n) => n.provider_payload().as_ref().clone(),
    };
    let (resp01, resp02, from_raw) = match input {
        AnthropicResponseGraphInput::Raw(r) => (Some(r), None, true),
        AnthropicResponseGraphInput::Normalized(n) => (None, Some(n), false),
    };
    let (accumulated_items, accumulated_usage) = match refill.as_ref() {
        Some(r) => (
            Some(r.accumulated_items.clone()),
            r.accumulated_usage.clone(),
        ),
        None => (None, None),
    };

    let state = Arc::new(Mutex::new(State {
        request_id: request_id.to_string(),
        response_hook_profile: response_hook_profile
            .clone()
            .with_complete_provider_attempt(true),
        hooks: compile_v3_hub_relay_response_hooks(),
        resp01,
        compat: None,
        resp02,
        resp03: None,
        resp05: None,
        has_refill: refill.is_some(),
        accumulated_items,
        accumulated_usage,
        refill_round: None,
        has_source_summary: false,
        source_terminal_completed: false,
        project_client_response: Some(project_client_response),
        trace: Vec::new(),
        typed_error: None,
    }));

    let s1 = Arc::clone(&state);
    let s2 = Arc::clone(&state);
    let s3 = Arc::clone(&state);
    let s4 = Arc::clone(&state);
    let s5 = Arc::clone(&state);

    let operators = vec![
        crate::operation_runner::closure_graph_op(
            "routecodex.v3.operation.adjust_provider_private_response",
            move |payload| {
                let mut g = s1
                    .lock()
                    .map_err(|_| "anthropic response state poisoned".to_string())?;
                if !from_raw {
                    return Ok(payload);
                }
                let mut resp01 = g
                    .resp01
                    .take()
                    .ok_or_else(|| "resp01 missing".to_string())?;
                let profile = resp01.compatibility_profile.clone();
                let compat_payload =
                    match crate::hub_v1::provider_resp_compat_02_provider_compat::apply_v3_provider_resp_compat(
                        &resp01,
                        &profile,
                    ) {
                        Ok(v) => v,
                        Err(err) => {
                            let msg = err.reason.clone();
                            g.typed_error = Some(V3AnthropicRelayRuntimeError::Target(msg.clone()));
                            return Err(msg);
                        }
                    };
                resp01.payload = V3HubResponsePayload(Arc::new(compat_payload.clone()));
                g.compat = Some(ProviderRespCompat02ProviderCompat {
                    previous: resp01,
                    profile,
                });
                g.trace.push("ProviderRespCompat02ProviderCompat");
                Ok(compat_payload)
            },
        ),
        crate::operation_runner::closure_graph_op(
            "routecodex.v3.operation.normalize_provider_response",
            move |payload| {
                let mut g = s2
                    .lock()
                    .map_err(|_| "anthropic response state poisoned".to_string())?;
                let resp02 = if from_raw {
                    let compat = g
                        .compat
                        .take()
                        .ok_or_else(|| "compat missing".to_string())?;
                    let req_id = g.request_id.clone();
                    let r2 = match build_v3_hub_resp_inbound_02_from_provider_resp_compat_02_with_chat_request_and_request_id(
                        compat,
                        None,
                        Some(&req_id),
                    ) {
                        Ok(r2) => r2,
                        Err(err) => {
                            g.typed_error = Some(V3AnthropicRelayRuntimeError::Target(err.clone()));
                            return Err(err);
                        }
                    };
                    g.trace.push("V3HubRespInbound02Normalized");
                    r2
                } else {
                    g.resp02
                        .take()
                        .ok_or_else(|| "resp02 missing".to_string())?
                };
                let resp02_payload = resp02.provider_raw().payload.0.clone();
                if !crate::hub_v1::v3_provider_json_attempt_has_deliverable_business_content(
                    resp02.semantic_protocol(),
                    &resp02_payload,
                ) {
                    g.typed_error = Some(V3AnthropicRelayRuntimeError::ProviderResponseEmpty);
                    return Err("provider response empty".to_string());
                }
                g.has_source_summary = g.has_refill
                    && super::resp_chat_process_03_governed::has_v3_source_explicit_nonempty_summary(
                        &resp02_payload,
                    );
                let out = if from_raw {
                    resp02.provider_payload().as_ref().clone()
                } else {
                    payload
                };
                g.resp02 = Some(resp02);
                Ok(out)
            },
        ),
        crate::operation_runner::closure_graph_op(
            "routecodex.v3.operation.govern_chat_response",
            move |_payload| {
                let mut g = s3
                    .lock()
                    .map_err(|_| "anthropic response state poisoned".to_string())?;
                let resp02 = g
                    .resp02
                    .take()
                    .ok_or_else(|| "resp02 missing".to_string())?;
                let resp03 = match g.hooks.govern(resp02, &g.response_hook_profile) {
                    Ok(r3) => r3,
                    Err(err) => {
                        let typed = V3AnthropicRelayRuntimeError::from(err);
                        let msg = typed.to_string();
                        g.typed_error = Some(typed);
                        return Err(msg);
                    }
                };
                g.trace.push("V3HubRespChatProcess03Governed");
                let resp03 = resp03.into_governed();
                g.source_terminal_completed = resp03.previous.source_terminal_completed;
                if g.has_refill {
                    let finalized_response = resp03.finalized_payload().clone();
                    let governed_completed = finalized_response
                        .get("status")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        == Some("completed");
                    g.refill_round = Some(crate::hub_v1::relay_runtime_core::V3RelayChatProcessRound {
                        facts: super::resp_chat_process_03_governed::V3ChatProcessGovernedFacts {
                            tool_calls: super::resp_chat_process_03_governed::collect_v3_governed_response_tool_calls(
                                &finalized_response,
                            ),
                            has_source_summary: g.has_source_summary,
                        },
                        response_completed: governed_completed || g.source_terminal_completed,
                        finalized_response,
                    });
                }
                let out = resp03.provider_payload().clone();
                g.resp03 = Some(resp03);
                Ok(out)
            },
        ),
        crate::operation_runner::closure_graph_op(
            "routecodex.v3.operation.inverse_project_client_response",
            move |mut payload| {
                let mut g = s4
                    .lock()
                    .map_err(|_| "anthropic response state poisoned".to_string())?;
                let resp03 = g
                    .resp03
                    .take()
                    .ok_or_else(|| "resp03 missing".to_string())?;
                if let Some(accumulated_items) = g.accumulated_items.as_deref() {
                    super::resp_chat_process_03_governed::apply_v3_chat_process_refill_accumulation(
                        &mut payload,
                        accumulated_items,
                        g.accumulated_usage.as_ref(),
                    );
                }
                let projector = g
                    .project_client_response
                    .take()
                    .ok_or_else(|| "projector missing".to_string())?;
                let projected = match projector(&payload) {
                    Ok(v) => v,
                    Err(err) => {
                        let msg = err.to_string();
                        g.typed_error = Some(err);
                        return Err(msg);
                    }
                };
                g.resp05 = Some(
                    super::resp_outbound_05_client_semantic::build_v3_hub_resp_outbound_05_from_v3_hub_resp_chat_process_03_with_client_payload(
                        resp03,
                        projected.clone(),
                    ),
                );
                g.trace.push("V3HubRespOutbound05ClientSemantic");
                Ok(projected)
            },
        ),
        crate::operation_runner::closure_graph_op(
            "routecodex.v3.operation.frame_committed_client_response",
            move |payload| {
                let mut g = s5
                    .lock()
                    .map_err(|_| "anthropic response state poisoned".to_string())?;
                let _resp05 = g
                    .resp05
                    .take()
                    .ok_or_else(|| "resp05 missing".to_string())?;
                g.trace.push("V3ServerRespOutbound06ClientFrame");
                Ok(payload)
            },
        ),
    ];

    let graph_result =
        crate::operation_runner::run_precompiled_response_graph(initial_payload, operators);
    let mut g = state.lock().map_err(|_| {
        V3AnthropicRelayRuntimeError::ExecutionControlResponse(
            "anthropic response state poisoned".to_string(),
        )
    })?;
    trace.extend(g.trace.iter().copied());
    if let (Some(refill), Some(round)) = (refill, g.refill_round.take()) {
        refill.round = Some(round);
    }
    let _ = g.request_id.as_str();
    match graph_result {
        Ok(client_response) => Ok((client_response, V3RuntimeStreamObservation::default())),
        Err(runner_error) => Err(g.typed_error.take().unwrap_or_else(|| {
            V3AnthropicRelayRuntimeError::ExecutionControlResponse(format!(
                "response graph execution failed: {runner_error}"
            ))
        })),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closeout_projection_preserves_typed_projector_error() {
        let marker = "anthropic-closeout-typed-projector-marker";
        let response = build_v3_provider_resp_inbound_01_raw(
            serde_json::json!({
                "id": "resp_closeout_typed_error",
                "status": "completed",
                "output": [{
                    "type": "message",
                    "role": "assistant",
                    "content": [{"type": "output_text", "text": "hello"}]
                }]
            }),
            V3HubEntryProtocol::Anthropic,
            V3HubProviderWireProtocol::Responses,
            V3HubExecutionMode::Relay,
            V3HubInvocationSource::Client,
            V3HubTransportIntent::Json,
        );
        let profile = V3HubRelayResponseHookProfile::empty();
        let mut trace = Vec::new();

        let error = closeout_anthropic_relay_response(
            response,
            "req-closeout-typed-error",
            &profile,
            &mut trace,
            None,
            |payload| {
                assert_eq!(payload["id"], "resp_closeout_typed_error");
                Err(V3AnthropicRelayRuntimeError::Target(marker.to_string()))
            },
        )
        .expect_err("typed projector failure must fail the closeout");

        match error {
            V3AnthropicRelayRuntimeError::Target(reason) => assert_eq!(reason, marker),
            other => panic!("typed projector error changed variant: {other:?}"),
        }
    }
}
