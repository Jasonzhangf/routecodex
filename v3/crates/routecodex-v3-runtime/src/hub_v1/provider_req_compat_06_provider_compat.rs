use super::{
    classify_v3_provider_compat_error, provider_protocol_compat_id, ProviderReqCompat06Projected,
    V3HubOpaquePayload, V3HubProviderWireProtocol, V3HubReqOutbound07ProviderSemantic,
    V3ProviderCompatError, V3ProviderCompatProfileId,
};
use crate::operation_runner::provider_request::RequestStage;
use crate::projection_drop_log::V3ProjectionDropRecord;
use provider_compat_core::opencode_zen_tcm::{
    apply_opencode_zen_tcm_request, compile_opencode_zen_tcm_bridge, OpencodeZenTcmBridgeBinding,
    PROFILE as OPENCODE_ZEN_TCM_PROFILE,
};
use provider_compat_core::req_outbound_stage3_compat::{AdapterContext, ReqOutboundCompatInput};
use provider_compat_core::{
    apply_request_compat, compile_custom_tool_function_binding,
    run_req_outbound_stage3_compat_with_drops, CompatProfileSpec, CompatRequestContext,
    CustomToolFunctionBinding, ToolTransport, CUSTOM_TOOL_FUNCTION_PROFILE,
};
use serde_json::Value;
use std::sync::Arc;

use routecodex_v3_target::V3TargetCandidate;

/// Clones share this attempt's restore state, including SSE assembly.
#[derive(Debug, Clone)]
pub(crate) struct V3CompatRestorePlan(pub(crate) Arc<provider_compat_core::CompatRestorePlan>);

impl PartialEq for V3CompatRestorePlan {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}
impl Eq for V3CompatRestorePlan {}

#[derive(Debug)]
struct AdjustProviderPrivateRequestOutcome {
    restore_plan: Option<V3CompatRestorePlan>,
    opencode_zen_tcm_bridge: Option<OpencodeZenTcmBridgeBinding>,
    custom_tool_function_binding: Option<CustomToolFunctionBinding>,
    projection_drops: Vec<V3ProjectionDropRecord>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ProviderReqCompat06ProviderCompat {
    pub(crate) restore_plan: Option<V3CompatRestorePlan>,
    pub(crate) previous: V3HubReqOutbound07ProviderSemantic,
    pub(crate) profile: V3ProviderCompatProfileId,
    pub(crate) payload: V3HubOpaquePayload,
    pub(crate) opencode_zen_tcm_bridge: Option<OpencodeZenTcmBridgeBinding>,
    pub(crate) custom_tool_function_binding: Option<CustomToolFunctionBinding>,
    pub(crate) namespace_registry:
        provider_compat_core::namespace_tools::NamespaceToolIdentityRegistry,
}

pub fn build_provider_req_compat_06_from_v3_hub_req_outbound_07(
    input: V3HubReqOutbound07ProviderSemantic,
) -> Result<ProviderReqCompat06Projected, V3ProviderCompatError> {
    let profile = V3ProviderCompatProfileId::from_config(
        input.selected_target().compatibility_profile.as_deref(),
    );
    let error_profile = profile.as_str().to_string();
    let (body, mut output) = RequestStage::Compat.run(
        input.provider_semantic_payload().clone(),
        None,
        move |body| {
            let mut output = adjust_relay_provider_request(input, body)?;
            let body = Arc::unwrap_or_clone(std::mem::take(&mut output.node.payload.0));
            Ok((body, output))
        },
        |error| V3ProviderCompatError::other("request_operator", error_profile, error),
    )?;
    output.node.payload.0 = Arc::new(body);
    Ok(output)
}

pub(crate) fn adjust_relay_provider_request(
    input: V3HubReqOutbound07ProviderSemantic,
    body: Value,
) -> Result<ProviderReqCompat06Projected, V3ProviderCompatError> {
    let profile = V3ProviderCompatProfileId::from_config(
        input.selected_target().compatibility_profile.as_deref(),
    );
    let (output, outcome) = apply_provider_private_request(
        body,
        input.selected_target(),
        input.provider_protocol,
        &profile,
        input.governed_payload(),
        input.previous.previous.execution,
        input.entry_protocol(),
    )?;
    let namespace_registry = input.namespace_registry.clone();
    let mut drops = input.drops.clone();
    let AdjustProviderPrivateRequestOutcome {
        mut restore_plan,
        opencode_zen_tcm_bridge,
        custom_tool_function_binding,
        projection_drops,
    } = outcome;
    let flat_aliases = namespace_registry.flat_function_restore_aliases();
    if !flat_aliases.is_empty() {
        let mut plan = restore_plan
            .take()
            .map(|existing| {
                let mut cloned = provider_compat_core::CompatRestorePlan::default();
                cloned.namespace_aliases = existing.0.namespace_aliases.clone();
                cloned.xml_aliases = existing.0.xml_aliases.clone();
                cloned.response_fields = existing.0.response_fields.clone();
                cloned.zen_tcm_binding = existing.0.zen_tcm_binding.clone();
                if let Some(binding) = &custom_tool_function_binding {
                    cloned.set_custom_binding(binding.clone());
                }
                cloned
            })
            .unwrap_or_default();
        for (wire, alias) in flat_aliases {
            plan.namespace_aliases.entry(wire).or_insert(alias);
        }
        restore_plan = Some(V3CompatRestorePlan(Arc::new(plan)));
    }
    drops.extend(projection_drops);
    Ok(ProviderReqCompat06Projected {
        node: ProviderReqCompat06ProviderCompat {
            restore_plan,
            previous: input,
            profile,
            payload: V3HubOpaquePayload(Arc::new(output)),
            opencode_zen_tcm_bridge,
            custom_tool_function_binding,
            namespace_registry,
        },
        drops,
    })
}

#[allow(clippy::too_many_arguments)]
fn apply_provider_private_request(
    payload: Value,
    selected_target: &V3TargetCandidate,
    provider_protocol: V3HubProviderWireProtocol,
    profile: &V3ProviderCompatProfileId,
    governed_source: &Value,
    execution_mode: super::V3HubExecutionMode,
    entry_protocol: super::V3HubEntryProtocol,
) -> Result<(Value, AdjustProviderPrivateRequestOutcome), V3ProviderCompatError> {
    let (mut payload, custom_tool_function_binding, projection_drops, mut restore_plan) =
        adjust_v3_provider_request(payload, selected_target, provider_protocol, profile)?;
    let opencode_zen_tcm_bridge = if profile
        .as_str()
        .eq_ignore_ascii_case(OPENCODE_ZEN_TCM_PROFILE)
        && entry_protocol == super::V3HubEntryProtocol::Responses
        && provider_protocol == V3HubProviderWireProtocol::OpenAiChat
        && execution_mode == super::V3HubExecutionMode::Relay
    {
        compile_opencode_zen_tcm_bridge(governed_source, &payload)
    } else {
        None
    };
    if let Some(binding) = &opencode_zen_tcm_bridge {
        apply_opencode_zen_tcm_request(&mut payload, binding);
        restore_plan
            .get_or_insert_with(Default::default)
            .zen_tcm_binding = Some(binding.clone());
    }
    Ok((
        payload,
        AdjustProviderPrivateRequestOutcome {
            restore_plan: restore_plan.map(|plan| V3CompatRestorePlan(Arc::new(plan))),
            opencode_zen_tcm_bridge,
            custom_tool_function_binding,
            projection_drops,
        },
    ))
}

#[cfg(test)]
pub(crate) fn apply_v3_provider_req_compat_to_provider_payload(
    payload: Value,
    selected: &routecodex_v3_target::V3TargetCandidate,
    provider_protocol: V3HubProviderWireProtocol,
    profile: &V3ProviderCompatProfileId,
) -> Result<(Value, Option<CustomToolFunctionBinding>), V3ProviderCompatError> {
    let (projected, binding, _drops, _restore_plan) =
        apply_v3_provider_req_compat_to_provider_payload_with_drops(
            payload,
            selected,
            provider_protocol,
            profile,
        )?;
    Ok((projected, binding))
}

pub(crate) type V3ProviderRequestCompatProjection = (
    Value,
    Option<CustomToolFunctionBinding>,
    Vec<V3ProjectionDropRecord>,
    Option<provider_compat_core::CompatRestorePlan>,
);

#[cfg(test)]
fn apply_v3_provider_req_compat_to_provider_payload_with_drops(
    payload: Value,
    selected: &V3TargetCandidate,
    provider_protocol: V3HubProviderWireProtocol,
    profile: &V3ProviderCompatProfileId,
) -> Result<V3ProviderRequestCompatProjection, V3ProviderCompatError> {
    let selected = selected.clone();
    let selected_profile = profile.clone();
    let (payload, (binding, drops, restore_plan)) = RequestStage::Compat.run(
        payload,
        None,
        move |payload| {
            let (payload, binding, drops, restore_plan) = adjust_v3_provider_request(
                payload,
                &selected,
                provider_protocol,
                &selected_profile,
            )?;
            Ok((payload, (binding, drops, restore_plan)))
        },
        |error| classify_v3_provider_compat_error("request", profile, error),
    )?;
    Ok((payload, binding, drops, restore_plan))
}

pub(crate) fn adjust_v3_provider_request(
    payload: Value,
    selected: &routecodex_v3_target::V3TargetCandidate,
    provider_protocol: V3HubProviderWireProtocol,
    profile: &V3ProviderCompatProfileId,
) -> Result<V3ProviderRequestCompatProjection, V3ProviderCompatError> {
    let mut drops = Vec::new();
    let custom_tool_function_binding = (profile
        .as_str()
        .eq_ignore_ascii_case(CUSTOM_TOOL_FUNCTION_PROFILE)
        && provider_protocol == V3HubProviderWireProtocol::Responses)
        .then(|| compile_custom_tool_function_binding(&payload));
    let compiled_custom = custom_tool_function_binding.is_some();
    // The core declaration owns reversible custom transport. Legacy profiles
    // retain their IDs and private behavior during the staged migration.
    let legacy_profile = if compiled_custom {
        None
    } else {
        profile.as_optional_string()
    };
    let provider_key = format!(
        "{}:{}:{}:{}",
        selected.provider_id, selected.interface_id, selected.auth_alias, selected.model_id
    );
    let (result, omission_paths) =
        run_req_outbound_stage3_compat_with_drops(ReqOutboundCompatInput {
            payload,
            adapter_context: AdapterContext {
                compatibility_profile: legacy_profile.clone(),
                provider_protocol: Some(provider_protocol_compat_id(provider_protocol)),
                model_id: Some(selected.model_id.clone()),
                original_model_id: Some(selected.wire_model.clone()),
                provider_id: Some(selected.provider_id.clone()),
                provider_key: Some(provider_key.clone()),
                runtime_key: Some(provider_key),
                custom_tool_function_binding: custom_tool_function_binding.clone(),
                ..Default::default()
            },
            explicit_profile: legacy_profile,
        })
        .map_err(|reason| classify_v3_provider_compat_error("request", profile, reason))?;
    drops.extend(omission_paths.into_iter().map(|path| {
        V3ProjectionDropRecord::new(
            "openai-responses",
            path,
            "provider_profile_omitted_unrepresentable_content_part",
            serde_json::json!({"type":"encrypted_content","omitted":true}),
            "run_req_outbound_stage3_compat",
        )
    }));
    let mut result = result.payload;
    let restore_plan = if compiled_custom {
        let spec = CompatProfileSpec {
            protocol: Some("openai-responses".into()),
            tool_transport: ToolTransport::CustomFunction,
            ..Default::default()
        }
        .compile()
        .map_err(|error| {
            classify_v3_provider_compat_error("request", profile, error.to_string())
        })?;
        let restore_plan = apply_request_compat(
            &mut result,
            &spec,
            &CompatRequestContext {
                provider_id: &selected.provider_id,
                model_id: &selected.model_id,
                protocol: &provider_protocol_compat_id(provider_protocol),
                learned_denylist: None,
            },
        )
        .map_err(|error| {
            classify_v3_provider_compat_error("request", profile, error.to_string())
        })?;
        Some(restore_plan)
    } else {
        None
    };
    if selected
        .pool_ids
        .first()
        .is_some_and(|pool| pool == "default")
        && !selected.supports_vision()
    {
        image_placeholder::project_default_text_attempt_images(&mut result, provider_protocol);
    }
    project_reasoning_effort_for_selected_target_with_drops(
        &mut result,
        selected,
        provider_protocol,
        &mut drops,
    )?;
    normalize_deepseek_tool_choice(&mut result, selected, provider_protocol);
    drop_glm_unsupported_chat_fields(&mut result, selected, provider_protocol);
    project_provider_declared_output_cap(&mut result, selected, provider_protocol);
    if let Some(effort) = selected.reasoning_effort {
        match provider_protocol {
            V3HubProviderWireProtocol::OpenAiChat => {
                result["reasoning_effort"] = serde_json::json!(effort);
            }
            V3HubProviderWireProtocol::Responses => {
                let reasoning = &mut result["reasoning"];
                if reasoning.is_null() {
                    *reasoning = serde_json::json!({});
                }
                let reasoning = reasoning.as_object_mut().ok_or_else(|| V3ProviderCompatError {
                    stage: "request_reasoning_effort_policy",
                    profile: profile.as_str().to_string(),
                    reason: "cannot represent configured reasoning.effort in non-object reasoning without replacing opaque business data".to_string(),
                    classification: super::provider_compat_error::V3ProviderCompatErrorClassification::RequestPayloadInvalid,
                })?;
                reasoning.insert("effort".to_string(), serde_json::json!(effort));
            }
            // Config compile excludes effort policies on these protocols.
            V3HubProviderWireProtocol::Anthropic
            | V3HubProviderWireProtocol::Gemini
            | V3HubProviderWireProtocol::OpenAiImages => {}
        }
    }
    Ok((result, custom_tool_function_binding, drops, restore_plan))
}

pub(crate) fn adjust_direct_provider_request(
    body: Value,
    candidate: &routecodex_v3_target::V3TargetCandidate,
    protocol: V3HubProviderWireProtocol,
    drop_context: Option<&crate::projection_drop_log::V3ProjectionDropContext>,
) -> Result<(Value, Option<CustomToolFunctionBinding>), V3ProviderCompatError> {
    let profile =
        V3ProviderCompatProfileId::from_config(candidate.compatibility_profile.as_deref());
    let (body, binding, mut drops, _) =
        adjust_v3_provider_request(body, candidate, protocol, &profile)?;
    if let Some(drop_context) = drop_context {
        drop_context.restamp_and_emit(&mut drops);
    }
    Ok((body, binding))
}

#[path = "operators/provider_compat/provider_req_compat_06_output_cap.rs"]
mod provider_req_compat_06_output_cap;
use provider_req_compat_06_output_cap::project_provider_declared_output_cap;

#[path = "operators/provider_compat/provider_req_compat_06_image_placeholder.rs"]
mod image_placeholder;
pub(crate) use image_placeholder::project_image_part;

#[path = "operators/provider_compat/provider_req_compat_06_reasoning_effort.rs"]
mod provider_req_compat_06_reasoning_effort;
use provider_req_compat_06_reasoning_effort::project_reasoning_effort_for_selected_target_with_drops;

#[path = "operators/provider_compat/provider_req_compat_06_deepseek.rs"]
mod provider_req_compat_06_deepseek;
use provider_req_compat_06_deepseek::{
    is_deepseek_compat_profile, is_v3_deepseek_v4_compat_model, normalize_deepseek_tool_choice,
};

#[path = "operators/provider_compat/provider_req_compat_06_glm.rs"]
mod provider_req_compat_06_glm;
use provider_req_compat_06_glm::drop_glm_unsupported_chat_fields;

#[cfg(test)]
#[path = "provider_req_compat_06_provider_compat_tests.rs"]
mod tests;
