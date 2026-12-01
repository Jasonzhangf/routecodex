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
    let graph_input = match input {
        AnthropicResponseGraphInput::Raw(r) => {
            crate::hub_v1::relay_runtime_core::V3RelayResponseGraphInput::Raw(r)
        }
        AnthropicResponseGraphInput::Normalized(n) => {
            crate::hub_v1::relay_runtime_core::V3RelayResponseGraphInput::Normalized(n)
        }
    };
    let (accumulated_items, accumulated_usage) = match refill.as_ref() {
        Some(r) => (
            Some(r.accumulated_items.clone()),
            r.accumulated_usage.clone(),
        ),
        None => (None, None),
    };
    let has_refill = refill.is_some();
    let req_id = request_id.to_string();
    let response_hook_profile = response_hook_profile
        .clone()
        .with_complete_provider_attempt(true);
    let hooks = compile_v3_hub_relay_response_hooks();
    let shared_facts = Arc::new(Mutex::new((
        false,
        None::<crate::hub_v1::relay_runtime_core::V3RelayChatProcessRound>,
    )));
    let facts_norm = Arc::clone(&shared_facts);
    let facts_gov = Arc::clone(&shared_facts);

    let client_response = crate::hub_v1::relay_runtime_core::run_v3_relay_response_json_graph(
        graph_input,
        trace,
        move |compat, existing_resp02| {
            let resp02 = match (compat, existing_resp02) {
                (Some(compat), _) => {
                    build_v3_hub_resp_inbound_02_from_provider_resp_compat_02_with_chat_request_and_request_id(
                        compat,
                        None,
                        Some(&req_id),
                    )
                    .map_err(V3AnthropicRelayRuntimeError::Target)?
                }
                (None, Some(resp02)) => resp02,
                (None, None) => {
                    return Err(V3AnthropicRelayRuntimeError::Target(
                        "resp02 missing".to_string(),
                    ));
                }
            };
            let resp02_payload = resp02.provider_raw().payload.0.clone();
            if !crate::hub_v1::v3_provider_json_attempt_has_deliverable_business_content(
                resp02.semantic_protocol(),
                &resp02_payload,
            ) {
                return Err(V3AnthropicRelayRuntimeError::ProviderResponseEmpty);
            }
            let has_source_summary = has_refill
                && super::resp_chat_process_03_governed::has_v3_source_explicit_nonempty_summary(
                    &resp02_payload,
                );
            if let Ok(mut f) = facts_norm.lock() {
                f.0 = has_source_summary;
            }
            Ok(resp02)
        },
        move |resp02| {
            let resp03 = hooks
                .govern(resp02, &response_hook_profile)
                .map_err(V3AnthropicRelayRuntimeError::from)?
                .into_governed();
            if has_refill {
                let has_source_summary = facts_gov.lock().map(|f| f.0).unwrap_or(false);
                let finalized_response = resp03.finalized_payload().clone();
                let governed_completed = finalized_response
                    .get("status")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    == Some("completed");
                let round = crate::hub_v1::relay_runtime_core::V3RelayChatProcessRound {
                    facts: super::resp_chat_process_03_governed::V3ChatProcessGovernedFacts {
                        tool_calls: super::resp_chat_process_03_governed::collect_v3_governed_response_tool_calls(
                            &finalized_response,
                        ),
                        has_source_summary,
                    },
                    response_completed: governed_completed
                        || resp03.previous.source_terminal_completed,
                    finalized_response,
                };
                if let Ok(mut f) = facts_gov.lock() {
                    f.1 = Some(round);
                }
            }
            Ok(resp03)
        },
        move |resp03, mut payload| {
            if let Some(accumulated_items) = accumulated_items.as_deref() {
                super::resp_chat_process_03_governed::apply_v3_chat_process_refill_accumulation(
                    &mut payload,
                    accumulated_items,
                    accumulated_usage.as_ref(),
                );
            }
            let projected = project_client_response(&payload)?;
            Ok(
                super::resp_outbound_05_client_semantic::build_v3_hub_resp_outbound_05_from_v3_hub_resp_chat_process_03_with_client_payload(
                    resp03,
                    projected,
                ),
            )
        },
        Ok,
        |err| V3AnthropicRelayRuntimeError::Target(err.reason),
        |err| {
            V3AnthropicRelayRuntimeError::ExecutionControlResponse(format!(
                "response graph execution failed: {err}"
            ))
        },
    )?;
    if let (Some(refill), Some(round)) = (
        refill,
        shared_facts.lock().ok().and_then(|mut f| f.1.take()),
    ) {
        refill.round = Some(round);
    }
    Ok((client_response, V3RuntimeStreamObservation::default()))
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
