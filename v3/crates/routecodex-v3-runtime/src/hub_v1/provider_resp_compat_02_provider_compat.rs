use super::{
    classify_v3_provider_compat_error, provider_protocol_compat_id, V3HubResponsePayload,
    V3ProviderCompatError, V3ProviderCompatProfileId, V3ProviderRespInbound01Raw,
};
use provider_compat_core::opencode_zen_tcm::PROFILE as OPENCODE_ZEN_TCM_PROFILE;
use provider_compat_core::req_outbound_stage3_compat::{
    run_resp_inbound_stage3_compat, AdapterContext, ReqOutboundCompatInput,
};
use provider_compat_core::{restore_response_compat, CompatRestorePlan};
use serde_json::Value;
use std::sync::Arc;

const OPERATOR_NAME: &str = "routecodex.v3.operation.adjust_provider_private_response";

crate::operation_runner::define_graph_callback_operator!(
    AdjustProviderPrivateResponseGraphOperator,
    OPERATOR_NAME
);

#[derive(Debug, Clone, PartialEq)]
pub struct ProviderRespCompat02ProviderCompat {
    pub(crate) previous: V3ProviderRespInbound01Raw,
    pub(crate) profile: V3ProviderCompatProfileId,
}

pub fn build_provider_resp_compat_02_from_v3_provider_resp_inbound_01(
    mut input: V3ProviderRespInbound01Raw,
) -> Result<ProviderRespCompat02ProviderCompat, V3ProviderCompatError> {
    let profile = input.compatibility_profile.clone();
    let payload = apply_v3_provider_resp_compat(&mut input, &profile)?;
    input.payload = V3HubResponsePayload(Arc::new(payload));
    Ok(ProviderRespCompat02ProviderCompat {
        previous: input,
        profile,
    })
}

pub async fn build_provider_resp_compat_02_from_v3_provider_resp_inbound_01_sse(
    input: V3ProviderRespInbound01Raw,
) -> Result<ProviderRespCompat02ProviderCompat, V3ProviderCompatError> {
    build_provider_resp_compat_02_from_v3_provider_resp_inbound_01_sse_with_observation(
        input,
        &super::V3RuntimeStreamObservation::default(),
    )
    .await
}

pub async fn build_provider_resp_compat_02_from_v3_provider_resp_inbound_01_sse_with_observation(
    mut input: V3ProviderRespInbound01Raw,
    observation: &super::V3RuntimeStreamObservation,
) -> Result<ProviderRespCompat02ProviderCompat, V3ProviderCompatError> {
    let provider_protocol = input.provider_protocol;
    let chunks = input.take_raw_sse_chunks().ok_or_else(|| {
        classify_v3_provider_compat_error(
            "response",
            &input.compatibility_profile,
            "ProviderRespInbound01Raw missing SSE chunks".to_string(),
        )
    })?;
    let provider = Box::pin(futures_util::stream::iter(
        chunks.into_iter().map(|chunk| Ok(chunk.into())),
    ));
    let payload =
        super::responses_relay_runtime::materialize_v3_provider_sse_as_canonical_response_with_observation(
            input.entry_protocol,
            provider_protocol,
            provider,
            observation,
        )
        .await
        .map_err(|error| {
            classify_v3_provider_compat_error(
                "response",
                &input.compatibility_profile,
                error.to_string(),
            )
        })?;
    input.payload = V3HubResponsePayload(Arc::new(payload));
    build_provider_resp_compat_02_from_v3_provider_resp_inbound_01(input)
}

impl ProviderRespCompat02ProviderCompat {
    pub fn profile(&self) -> &V3ProviderCompatProfileId {
        &self.profile
    }

    pub(crate) fn raw(&self) -> &V3ProviderRespInbound01Raw {
        &self.previous
    }

    pub(crate) fn raw_mut(&mut self) -> &mut V3ProviderRespInbound01Raw {
        &mut self.previous
    }
}

fn apply_v3_provider_resp_compat(
    input: &mut V3ProviderRespInbound01Raw,
    profile: &V3ProviderCompatProfileId,
) -> Result<Value, V3ProviderCompatError> {
    let mut payload = run_resp_inbound_stage3_compat(ReqOutboundCompatInput {
        payload: Arc::unwrap_or_clone(std::mem::take(&mut input.payload.0)),
        adapter_context: AdapterContext {
            compatibility_profile: profile.as_optional_string(),
            provider_protocol: Some(provider_protocol_compat_id(input.provider_protocol)),
            custom_tool_function_binding: None,
            ..Default::default()
        },
        explicit_profile: profile.as_optional_string(),
    })
    .map(|result| result.payload)
    .map_err(|reason| classify_v3_provider_compat_error("response", profile, reason))?;
    if let Some(plan) = &input.restore_plan {
        provider_compat_core::restore_response_compat(&mut payload, &plan.0).map_err(|error| {
            classify_v3_provider_compat_error("response", profile, error.to_string())
        })?;
        return Ok(payload);
    }
    let mut restore_plan = CompatRestorePlan::default();
    if profile
        .as_str()
        .eq_ignore_ascii_case(provider_compat_core::CUSTOM_TOOL_FUNCTION_PROFILE)
        && input.provider_protocol == super::V3HubProviderWireProtocol::Responses
    {
        if let Some(binding) = &input.custom_tool_function_binding {
            restore_plan.set_custom_binding(binding.clone());
        }
    }
    if profile
        .as_str()
        .eq_ignore_ascii_case(OPENCODE_ZEN_TCM_PROFILE)
        && input.entry_protocol == super::V3HubEntryProtocol::Responses
        && input.provider_protocol == super::V3HubProviderWireProtocol::OpenAiChat
        && input.execution == super::V3HubExecutionMode::Relay
    {
        if let Some(binding) = &input.opencode_zen_tcm_bridge {
            restore_plan.zen_tcm_binding = Some(binding.clone());
        }
    }
    restore_response_compat(&mut payload, &restore_plan).map_err(|error| {
        classify_v3_provider_compat_error("response", profile, error.to_string())
    })?;
    Ok(payload)
}

#[cfg(test)]
mod tests {
    use super::*;
    use provider_compat_core::{
        compile_custom_tool_function_binding, CUSTOM_TOOL_FUNCTION_PROFILE,
    };
    use serde_json::json;

    #[test]
    fn canonical_adjust_node_moves_the_owned_response_payload() {
        let input = super::super::build_v3_provider_resp_inbound_01_raw(
            json!({"id": "resp_compat_owned"}),
            super::super::V3HubEntryProtocol::Responses,
            super::super::V3HubProviderWireProtocol::Responses,
            super::super::V3HubExecutionMode::Relay,
            super::super::V3HubInvocationSource::Client,
            super::super::V3HubTransportIntent::Json,
        );
        let original_id = input.payload.0["id"].as_str().unwrap().as_ptr();

        let output = build_provider_resp_compat_02_from_v3_provider_resp_inbound_01(input).unwrap();

        assert_eq!(output.raw().payload.0["id"], "resp_compat_owned");
        assert_eq!(
            output.raw().payload.0["id"].as_str().unwrap().as_ptr(),
            original_id,
            "the Compat operator should consume its uniquely owned response"
        );
    }

    #[test]
    fn canonical_adjust_node_executes_the_real_custom_tool_response_compat() {
        let binding = compile_custom_tool_function_binding(&json!({
            "tools": [{"type": "custom", "name": "apply_patch"}]
        }));
        let wire_name = binding
            .wire_name_for("apply_patch")
            .expect("custom tool binding must expose its provider wire name");
        let input = super::super::build_v3_provider_resp_inbound_01_raw_with_compat_profile(
            json!({
                "output": [{
                    "type": "function_call",
                    "call_id": "call_sdk",
                    "name": wire_name,
                    "arguments": "{\"input\":\"patch\"}"
                }]
            }),
            super::super::V3ProviderRespInbound01RawContext::new(
                super::super::V3HubEntryProtocol::Responses,
                super::super::V3HubProviderWireProtocol::Responses,
                super::super::V3HubExecutionMode::Relay,
                super::super::V3HubInvocationSource::Client,
                super::super::V3HubTransportIntent::Json,
            )
            .with_compatibility_profile(Some(CUSTOM_TOOL_FUNCTION_PROFILE))
            .with_custom_tool_function_binding(Some(binding)),
        );

        let output = build_provider_resp_compat_02_from_v3_provider_resp_inbound_01(input).unwrap();
        let payload = output.raw().payload.0.as_ref();

        assert_eq!(output.profile().as_str(), CUSTOM_TOOL_FUNCTION_PROFILE);
        assert_eq!(payload["output"][0]["type"], "custom_tool_call");
        assert_eq!(payload["output"][0]["name"], "apply_patch");
        assert_eq!(payload["output"][0]["input"], "patch");
    }

    #[test]
    fn canonical_adjust_node_preserves_typed_compat_failure_classification() {
        let input = super::super::build_v3_provider_resp_inbound_01_raw(
            json!({
                "object": "response",
                "output": [],
                "semantics": {"control": true}
            }),
            super::super::V3HubEntryProtocol::Responses,
            super::super::V3HubProviderWireProtocol::Responses,
            super::super::V3HubExecutionMode::Relay,
            super::super::V3HubInvocationSource::Client,
            super::super::V3HubTransportIntent::Json,
        );

        let error =
            build_provider_resp_compat_02_from_v3_provider_resp_inbound_01(input).unwrap_err();

        assert_eq!(
            error.classification(),
            super::super::V3ProviderCompatErrorClassification::PayloadBoundaryViolation
        );
        assert!(error.reason.contains("field=semantics"));
    }
}
