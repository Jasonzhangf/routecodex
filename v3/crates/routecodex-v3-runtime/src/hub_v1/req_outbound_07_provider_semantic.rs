use super::request_outbound_format::{
    project_outbound_payload_for_selected_target_protocol_with_drops,
    project_standard_request_transport_intent, V3OutboundTargetProtocol,
};
use super::{
    build_v3_anthropic_provider_request_source_from_chat_canonical_with_drops,
    build_v3_openai_chat_standard_request_from_chat_canonical_recording,
    build_v3_openai_responses_standard_request_for_selected_target_with_drops_and_options,
    classify_v3_provider_compat_error,
    encode_v3_responses_semantic_as_anthropic_request_with_drops, provider_protocol_compat_id,
    V3HubEntryProtocol, V3HubProviderWireProtocol, V3HubReqTarget06Resolved, V3HubTransportIntent,
    V3ProviderCompatError, V3ProviderCompatProfileId,
};
#[cfg(test)]
use crate::operation_runner::provider_request::RequestStage;
use crate::projection_drop_log::{V3ProjectionDropContext, V3ProjectionDropRecord};
use crate::selected_provider_model_binding::{
    bind_v3_selected_provider_model, V3SelectedProviderModelBinding,
};
use provider_compat_core::namespace_tools::NamespaceToolIdentityRegistry;
use provider_compat_core::CUSTOM_TOOL_FUNCTION_PROFILE;
use serde_json::Value;
use std::sync::Arc;

#[derive(Debug, Clone, PartialEq)]
pub struct V3HubReqOutbound07ProviderSemantic {
    pub(crate) previous: V3HubReqTarget06Resolved,
    pub(crate) provider_protocol: V3HubProviderWireProtocol,
    pub(crate) standard_provider_payload: super::V3HubOpaquePayload,
    pub(crate) drops: Vec<V3ProjectionDropRecord>,
    pub(crate) namespace_registry: NamespaceToolIdentityRegistry,
}

#[cfg(test)]
pub fn build_v3_hub_req_outbound_07_from_v3_hub_req_target_06(
    input: V3HubReqTarget06Resolved,
    provider_protocol: V3HubProviderWireProtocol,
) -> Result<V3HubReqOutbound07ProviderSemantic, V3ProviderCompatError> {
    let payload = input.previous.governed_payload().clone();
    let profile = V3ProviderCompatProfileId::from_config(
        input.selected_target.compatibility_profile.as_deref(),
    );
    let (payload, mut output) = RequestStage::Project.run(
        payload,
        None,
        move |payload| {
            let mut output = project_relay_provider_request(input, provider_protocol, payload)?;
            let payload =
                Arc::unwrap_or_clone(std::mem::take(&mut output.standard_provider_payload.0));
            Ok((payload, output))
        },
        |message| classify_v3_provider_compat_error("request_protocol", &profile, message),
    )?;
    output.standard_provider_payload.0 = Arc::new(payload);
    Ok(output)
}

pub(crate) fn project_relay_provider_request(
    input: V3HubReqTarget06Resolved,
    provider_protocol: V3HubProviderWireProtocol,
    governed_payload: Value,
) -> Result<V3HubReqOutbound07ProviderSemantic, V3ProviderCompatError> {
    let profile = V3ProviderCompatProfileId::from_config(
        input.selected_target.compatibility_profile.as_deref(),
    );
    let projected = project_v3_operation_runner_standard_provider_request(
        &governed_payload,
        input.previous.previous.previous.previous.entry_protocol,
        input.previous.previous.previous.previous.transport_intent,
        provider_protocol,
        &input.selected_target,
    )
    .map_err(|error| classify_v3_provider_compat_error("request_protocol", &profile, error))?;
    Ok(V3HubReqOutbound07ProviderSemantic {
        previous: input,
        provider_protocol,
        standard_provider_payload: super::V3HubOpaquePayload(Arc::new(projected.payload)),
        drops: projected.drops,
        namespace_registry: projected.namespace_registry,
    })
}

impl V3HubReqOutbound07ProviderSemantic {
    pub(crate) fn selected_target(&self) -> &routecodex_v3_target::V3TargetCandidate {
        &self.previous.selected_target
    }

    pub(crate) fn entry_protocol(&self) -> V3HubEntryProtocol {
        self.previous
            .previous
            .previous
            .previous
            .previous
            .entry_protocol
    }

    #[cfg(test)]
    pub(crate) fn provider_semantic_payload(&self) -> &Value {
        &self.standard_provider_payload.0
    }

    pub(crate) fn governed_payload(&self) -> &Value {
        self.previous.previous.governed_payload()
    }
}

pub(crate) struct V3HubReqOutbound07StandardProjection {
    pub(crate) payload: Value,
    pub(crate) drops: Vec<V3ProjectionDropRecord>,
    pub(crate) namespace_registry: NamespaceToolIdentityRegistry,
}

pub(crate) fn project_v3_operation_runner_standard_provider_request(
    governed_payload: &Value,
    entry_protocol: V3HubEntryProtocol,
    transport_intent: V3HubTransportIntent,
    provider_protocol: V3HubProviderWireProtocol,
    selected: &routecodex_v3_target::V3TargetCandidate,
) -> Result<V3HubReqOutbound07StandardProjection, String> {
    let mut drops = Vec::new();
    let mut namespace_registry = NamespaceToolIdentityRegistry::from_request(
        governed_payload,
        &provider_protocol_compat_id(provider_protocol),
    )?;
    let mut provider_protocol_payload = match provider_protocol {
        V3HubProviderWireProtocol::OpenAiChat => {
            let (payload, openai_chat_drops) =
                build_v3_openai_chat_standard_request_from_chat_canonical_recording(
                    governed_payload,
                    &V3ProjectionDropContext::disabled(),
                )?;
            drops.extend(openai_chat_drops);
            payload
        }
        V3HubProviderWireProtocol::Responses => {
            // The custom-tool-function compat profile owns the custom→function
            // adjustment, so the standard Responses projection keeps client
            // custom declarations on the wire for that later node.
            let preserve_responses_custom_tools = selected
                .compatibility_profile
                .as_deref()
                .is_some_and(|profile| profile.eq_ignore_ascii_case(CUSTOM_TOOL_FUNCTION_PROFILE));
            let (payload, responses_drops) =
                build_v3_openai_responses_standard_request_for_selected_target_with_drops_and_options(
                    governed_payload,
                    preserve_responses_custom_tools,
                )?;
            drops.extend(responses_drops);
            payload
        }
        V3HubProviderWireProtocol::Anthropic => {
            let (source, mut anthropic_drops) =
                build_v3_anthropic_provider_request_source_from_chat_canonical_with_drops(
                    governed_payload,
                    entry_protocol,
                )?;
            let (payload, semantic_drops) =
                encode_v3_responses_semantic_as_anthropic_request_with_drops(source)
                    .map_err(|error| error.to_string())?;
            anthropic_drops.extend(semantic_drops);
            drops.extend(anthropic_drops);
            payload
        }
        V3HubProviderWireProtocol::Gemini => {
            let (payload, gemini_drops) =
                project_outbound_payload_for_selected_target_protocol_with_drops(
                    governed_payload,
                    V3OutboundTargetProtocol::Gemini,
                    &selected.model_capabilities,
                )?;
            drops.extend(gemini_drops);
            payload
        }
        V3HubProviderWireProtocol::OpenAiImages => {
            return Err(
                "openai_images is Direct-only and cannot enter Relay outbound projection"
                    .to_string(),
            );
        }
    };
    project_standard_request_transport_intent(
        &mut provider_protocol_payload,
        entry_protocol,
        provider_protocol,
        transport_intent,
    );
    if provider_protocol == V3HubProviderWireProtocol::Responses {
        namespace_registry.bind_responses_flat_function_names(governed_payload);
        namespace_registry.project_request(&mut provider_protocol_payload, "openai-responses")?;
    } else if provider_protocol == V3HubProviderWireProtocol::OpenAiChat {
        namespace_registry.bind_openai_chat_flat_function_names(governed_payload);
        namespace_registry.project_flat_function_aliases(&mut provider_protocol_payload);
    }
    if entry_protocol == V3HubEntryProtocol::Responses {
        namespace_registry.project_responses_history_references(&mut provider_protocol_payload);
    }
    let payload = bind_v3_selected_provider_model(provider_protocol_payload, selected)
        .map(V3SelectedProviderModelBinding::into_payload)?;
    Ok(V3HubReqOutbound07StandardProjection {
        payload,
        drops,
        namespace_registry,
    })
}
