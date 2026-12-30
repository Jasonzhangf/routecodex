use super::*;
use crate::hub_v1::relay_runtime_core::V3RelayResponseGraphInput;

pub(super) async fn closeout_anthropic_relay_sse_response<F>(
    resp01: V3ProviderRespInbound01Raw,
    capture_source: &mut (dyn FnMut(&Value) + Send),
    request_id: &str,
    response_hook_profile: &V3HubRelayResponseHookProfile,
    projection_drop_context: &crate::projection_drop_log::V3ProjectionDropContext,
    client_transport: V3HubTransportIntent,
    trace: &mut Vec<&'static str>,
    refill: Option<&mut crate::hub_v1::relay_runtime_core::V3RelayRefillCarrier>,
    project_client_response: F,
) -> Result<(Value, V3RuntimeStreamObservation), V3AnthropicRelayRuntimeError>
where
    F: FnOnce(&Value, usize) -> Result<Value, V3AnthropicRelayRuntimeError> + Send + 'static,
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
    capture_source(resp02.provider_payload());
    run_anthropic_response_graph(
        if client_transport == V3HubTransportIntent::Sse {
            V3RelayResponseGraphInput::NormalizedForSse(resp02)
        } else {
            V3RelayResponseGraphInput::Normalized(resp02)
        },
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
    F: FnOnce(&Value, usize) -> Result<Value, V3AnthropicRelayRuntimeError> + Send + 'static,
{
    trace.push("V3ProviderRespInbound01Raw");
    let input = if resp01.transport_intent == V3HubTransportIntent::Sse {
        V3RelayResponseGraphInput::RawForSse(resp01)
    } else {
        V3RelayResponseGraphInput::Raw(resp01)
    };
    run_anthropic_response_graph(
        input,
        request_id,
        response_hook_profile,
        trace,
        refill,
        project_client_response,
    )
}

fn run_anthropic_response_graph<F>(
    input: V3RelayResponseGraphInput,
    request_id: &str,
    response_hook_profile: &V3HubRelayResponseHookProfile,
    trace: &mut Vec<&'static str>,
    refill: Option<&mut crate::hub_v1::relay_runtime_core::V3RelayRefillCarrier>,
    project_client_response: F,
) -> Result<(Value, V3RuntimeStreamObservation), V3AnthropicRelayRuntimeError>
where
    F: FnOnce(&Value, usize) -> Result<Value, V3AnthropicRelayRuntimeError> + Send + 'static,
{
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
    let round = Arc::new(Mutex::new(None));
    let governed_round = Arc::clone(&round);

    let client_response = crate::hub_v1::relay_runtime_core::run_v3_relay_response_json_graph(
        input,
        trace,
        move |compat| {
            build_v3_hub_resp_inbound_02_from_provider_resp_compat_02_with_chat_request_and_request_id(
                compat,
                None,
                Some(&req_id),
            )
            .map_err(V3AnthropicRelayRuntimeError::Target)
        },
        move |resp02| {
            let resp02_payload = resp02.provider_payload();
            // The materialized payload is already canonical Responses, but the
            // source wire was Anthropic and its native `stop_reason` was consumed
            // by the projection. Keep the source witness so a provider-declared
            // output-cap truncation stays deliverable.
            if !routecodex_v3_protocol_ir::provider_business_content::provider_json_attempt_has_deliverable_business_content_for_source(
                resp02.provider_raw().source_provider_protocol.into(),
                resp02.semantic_protocol().into(),
                resp02_payload,
            ) && !resp02.has_native_anthropic_search_result()
            {
                return Err(V3AnthropicRelayRuntimeError::ProviderResponseEmpty);
            }
            let has_source_summary = has_refill
                && super::resp_chat_process_03_governed::has_v3_source_explicit_nonempty_summary(
                    resp02_payload,
                );
            let resp03 = hooks
                .govern(resp02, &response_hook_profile)
                .map_err(V3AnthropicRelayRuntimeError::from)?
                .into_governed();
            if has_refill {
                let round = crate::hub_v1::relay_runtime_core::build_v3_relay_chat_process_round(
                    &resp03,
                    has_source_summary,
                    resp03.previous.source_terminal_completed,
                )?;
                if let Ok(mut output) = governed_round.lock() {
                    *output = Some(round);
                }
            }
            Ok(resp03)
        },
        move |mut payload| {
            if let Some(accumulated_items) = accumulated_items.as_deref() {
                super::resp_chat_process_03_governed::apply_v3_chat_process_refill_accumulation(
                    &mut payload,
                    accumulated_items,
                    accumulated_usage.as_ref(),
                );
            }
            let prior_output_items = accumulated_items.as_ref().map_or(0, Vec::len);
            project_client_response(&payload, prior_output_items)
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
        round.lock().ok().and_then(|mut output| output.take()),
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
            |payload, _| {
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
