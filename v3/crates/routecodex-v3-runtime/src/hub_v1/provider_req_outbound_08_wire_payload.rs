use super::{ProviderReqCompat06ProviderCompat, V3ProviderCompatProfileId};
use crate::operation_runner::provider_request::ProviderRequestStage;
use provider_compat_core::{
    namespace_tools::NamespaceToolIdentityRegistry, CustomToolFunctionBinding,
};
use routecodex_v3_provider_responses::{
    V3Provider12ResponsesWirePayload, V3ProviderError, V3ResponsesProviderTarget,
    V3ResponsesStreamIntent,
};
use serde_json::Value;

#[derive(Debug, thiserror::Error)]
pub enum V3ProviderReqOutbound08Error {
    #[error("provider target mismatch: {0}")]
    TargetMismatch(String),
    #[error("encoded provider-wire SDK node failed: {0}")]
    Runner(String),
    #[error("provider wire side-output holder is poisoned")]
    SideOutputPoisoned,
    #[error("provider wire operator omitted typed side output")]
    MissingSideOutput,
    #[error(transparent)]
    Provider(#[from] V3ProviderError),
}

#[derive(Debug, Clone, PartialEq)]
pub struct V3ProviderReqOutbound08WirePayload {
    pub(crate) previous: ProviderReqCompat06ProviderCompat,
    pub(crate) wire: Option<V3Provider12ResponsesWirePayload>,
}

pub fn build_v3_provider_req_outbound_08_wire_from_compat_06(
    input: ProviderReqCompat06ProviderCompat,
    request_id: impl Into<String>,
    target: V3ResponsesProviderTarget,
    stream_intent: Option<V3ResponsesStreamIntent>,
) -> Result<
    (
        V3ProviderReqOutbound08WirePayload,
        V3Provider12ResponsesWirePayload,
    ),
    V3ProviderReqOutbound08Error,
> {
    let node = build_v3_provider_req_outbound_08_with_trace(
        input,
        request_id,
        target,
        stream_intent,
        None,
    )?;
    let wire = node
        .wire
        .clone()
        .ok_or(V3ProviderReqOutbound08Error::MissingSideOutput)?;
    Ok((node, wire))
}

pub(crate) fn build_v3_provider_req_outbound_08_with_trace(
    input: ProviderReqCompat06ProviderCompat,
    request_id: impl Into<String>,
    target: V3ResponsesProviderTarget,
    stream_intent: Option<V3ResponsesStreamIntent>,
    trace: Option<&mut Vec<&'static str>>,
) -> Result<V3ProviderReqOutbound08WirePayload, V3ProviderReqOutbound08Error> {
    verify_target_matches_selection(&input, &target)?;
    let request_id = request_id.into();
    let binding = input.custom_tool_function_binding().cloned();
    let registry = input.namespace_registry.clone();
    let (body, mut wire) = ProviderRequestStage::Wire.run(
        input.provider_semantic_payload().clone(),
        trace,
        move |body| {
            let mut wire = build_provider_wire_payload(
                request_id,
                target,
                stream_intent,
                body,
                binding,
                registry,
            )?;
            Ok((std::mem::take(wire.body_mut()), wire))
        },
        V3ProviderReqOutbound08Error::Runner,
    )?;
    *wire.body_mut() = body;
    Ok(V3ProviderReqOutbound08WirePayload {
        previous: input,
        wire: Some(wire),
    })
}

fn verify_target_matches_selection(
    input: &ProviderReqCompat06ProviderCompat,
    target: &V3ResponsesProviderTarget,
) -> Result<(), V3ProviderReqOutbound08Error> {
    let selected = input.previous.selected_target();
    if target.provider_id != selected.provider_id {
        return Err(V3ProviderReqOutbound08Error::TargetMismatch(format!(
            "target provider {:?}, selected provider {:?}",
            target.provider_id, selected.provider_id
        )));
    }
    if target.interface_id != selected.interface_id {
        return Err(V3ProviderReqOutbound08Error::TargetMismatch(format!(
            "target interface {:?}, selected interface {:?}",
            target.interface_id, selected.interface_id
        )));
    }
    if target.canonical_model_id != selected.model_id {
        return Err(V3ProviderReqOutbound08Error::TargetMismatch(format!(
            "target canonical model {:?}, selected model {:?}",
            target.canonical_model_id, selected.model_id
        )));
    }
    if target.wire_model != selected.wire_model {
        return Err(V3ProviderReqOutbound08Error::TargetMismatch(format!(
            "target wire model {:?}, selected wire model {:?}",
            target.wire_model, selected.wire_model
        )));
    }
    Ok(())
}

fn build_provider_wire_payload(
    request_id: String,
    target: V3ResponsesProviderTarget,
    stream_intent: Option<V3ResponsesStreamIntent>,
    body: Value,
    custom_tool_function_binding: Option<CustomToolFunctionBinding>,
    namespace_registry: NamespaceToolIdentityRegistry,
) -> Result<V3Provider12ResponsesWirePayload, V3ProviderError> {
    let wire = routecodex_v3_provider_responses::wire::build_v3_provider_12_responses_wire_payload_with_registry(
        request_id,
        target,
        body,
        namespace_registry,
    )?;
    let wire = match stream_intent {
        Some(intent) => wire.with_stream_intent(intent),
        None => wire,
    };
    Ok(wire.with_custom_tool_function_binding(custom_tool_function_binding))
}

impl V3ProviderReqOutbound08WirePayload {
    pub(crate) fn compat_profile(&self) -> &V3ProviderCompatProfileId {
        self.previous.profile()
    }

    #[cfg(test)]
    pub(crate) fn provider_wire(&self) -> Option<&V3Provider12ResponsesWirePayload> {
        self.wire.as_ref()
    }

    pub(crate) fn provider_wire_mut(&mut self) -> Option<&mut V3Provider12ResponsesWirePayload> {
        self.wire.as_mut()
    }

    pub(crate) fn provider_protocol(&self) -> super::V3HubProviderWireProtocol {
        self.previous.previous.provider_protocol
    }

    #[cfg(test)]
    pub(super) fn from_test_parts(
        previous: ProviderReqCompat06ProviderCompat,
        wire: V3Provider12ResponsesWirePayload,
    ) -> Self {
        Self {
            previous,
            wire: Some(wire),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hub_v1::{
        build_provider_req_compat_06_from_v3_hub_req_outbound_07,
        build_v3_hub_req_chat_process_04_from_v3_hub_req_inbound_02,
        build_v3_hub_req_execution_05_from_v3_hub_req_chat_process_04,
        build_v3_hub_req_inbound_01_client_raw,
        build_v3_hub_req_inbound_02_result_from_v3_hub_req_inbound_01,
        build_v3_hub_req_outbound_07_from_v3_hub_req_target_06,
        build_v3_hub_req_target_06_from_v3_hub_req_execution_05, V3HubEntryProtocol,
        V3HubExecutionMode, V3HubInvocationSource, V3HubProviderWireProtocol,
        V3HubTargetResolution, V3HubTransportIntent,
    };
    use routecodex_v3_config::{
        V3ProviderRequestCleanupAuthoringConfig, V3ResponsesTransportKind, V3WebSearchExecutionMode,
    };
    use routecodex_v3_target::V3TargetCandidate;
    use serde_json::json;

    fn selected_candidate() -> V3TargetCandidate {
        V3TargetCandidate {
            provider_id: "selected-responses".to_string(),
            provider_type: "responses".to_string(),
            interface_id: "default".to_string(),
            auth_alias: "primary".to_string(),
            model_id: "canonical-model".to_string(),
            wire_model: "wire-model".to_string(),
            visible_model_ids: vec!["client-model".to_string()],
            model_capabilities: vec!["text".to_string(), "tools".to_string()],
            web_search_execution_mode: V3WebSearchExecutionMode::None,
            model_availability: None,
            max_context_tokens: None,
            max_tokens: None,
            context_token_estimate_scale_bps: 10_000,
            base_url: "https://provider.invalid/v1".to_string(),
            responses_process: None,
            responses_transport: V3ResponsesTransportKind::Http,
            websocket_v2_url: None,
            provider_request_cleanup: V3ProviderRequestCleanupAuthoringConfig::default(),
            reasoning_effort: None,
            request_timeout_ms: 300_000,
            priority: 0,
            weight: 1,
            sse_first_frame_timeout_ms: None,
            initial_concurrency_budget: 8,
            concurrency_acquire_timeout_ms: 60_000,
            compatibility_profile: None,
            headers: Default::default(),
            env_name: Some("TEST_KEY".to_string()),
            token_file: None,
            secret_file: None,
            secret_key: None,
            api_key: None,
            oauth_declaration: None,
            required_capabilities: Vec::new(),
            pool_ids: vec!["default".to_string()],
            occurrences: vec![routecodex_v3_target::V3TargetOccurrence {
                pool_id: "default".into(),
                tier_index: 0,
                plan_index: 0,
            }],
            default_pool_member: true,
            path: vec!["responses".to_string()],
        }
    }

    fn provider_target() -> V3ResponsesProviderTarget {
        let selected = selected_candidate();
        V3ResponsesProviderTarget {
            provider_id: selected.provider_id,
            interface_id: selected.interface_id,
            provider_type: selected.provider_type,
            base_url: selected.base_url,
            canonical_model_id: selected.model_id,
            wire_model: selected.wire_model,
            compatibility_profile: selected.compatibility_profile,
            headers: selected.headers,
            auth: routecodex_v3_provider_responses::V3ProviderAuthHandle {
                alias: "primary".to_string(),
                secret: routecodex_v3_provider_responses::V3ProviderAuthSecretHandle::ApiKey(
                    "test-secret".to_string(),
                ),
            },
            responses_transport: selected.responses_transport,
            websocket_v2_url: selected.websocket_v2_url,
            provider_request_cleanup: selected.provider_request_cleanup,
            request_timeout_ms: selected.request_timeout_ms,
            sse_first_frame_timeout_ms: selected.sse_first_frame_timeout_ms,
            initial_concurrency_budget: selected.initial_concurrency_budget,
            concurrency_acquire_timeout_ms: selected.concurrency_acquire_timeout_ms,
        }
    }

    fn compat(payload: Value) -> ProviderReqCompat06ProviderCompat {
        let req01 = build_v3_hub_req_inbound_01_client_raw(
            payload,
            V3HubEntryProtocol::OpenAiChat,
            V3HubInvocationSource::Client,
            V3HubTransportIntent::Json,
        );
        let req02 = build_v3_hub_req_inbound_02_result_from_v3_hub_req_inbound_01(req01).unwrap();
        let req04 = build_v3_hub_req_chat_process_04_from_v3_hub_req_inbound_02(req02);
        let req05 = build_v3_hub_req_execution_05_from_v3_hub_req_chat_process_04(
            req04,
            V3HubExecutionMode::Relay,
        );
        let req06 = build_v3_hub_req_target_06_from_v3_hub_req_execution_05(
            req05,
            V3HubTargetResolution::Routed,
            selected_candidate(),
        );
        let req07 = build_v3_hub_req_outbound_07_from_v3_hub_req_target_06(
            req06,
            V3HubProviderWireProtocol::Responses,
        )
        .expect("standard provider request");
        build_provider_req_compat_06_from_v3_hub_req_outbound_07(req07)
            .expect("provider request compat")
            .node
    }

    #[test]
    fn sdk_wire_preserves_body_model_namespace_and_stream() {
        let input = compat(json!({
            "model": "client-model",
            "messages": [{"role": "user", "content": "hello"}],
            "tools": [{
                "type": "namespace",
                "name": "mcp__test",
                "tools": [{"type": "function", "name": "lookup", "parameters": {"type": "object"}}]
            }]
        }));
        let (node, wire) = build_v3_provider_req_outbound_08_wire_from_compat_06(
            input,
            "r08-sdk",
            provider_target(),
            Some(V3ResponsesStreamIntent::Sse),
        )
        .expect("typed provider wire builder");
        assert_eq!(node.provider_wire(), Some(&wire));
        assert_eq!(wire.request_id(), "r08-sdk");
        assert_eq!(wire.stream_intent(), V3ResponsesStreamIntent::Sse);
        assert_eq!(wire.target().wire_model, "wire-model");
        assert_eq!(wire.body()["model"], "wire-model");
        assert_eq!(wire.body()["input"][0]["content"][0]["text"], "hello");
        assert_eq!(wire.body()["tools"][0]["name"], "mcp__test__lookup");
        assert_eq!(
            wire.namespace_identities()
                .get("mcp__test__lookup")
                .map(|alias| (alias.namespace.clone(), alias.name.clone())),
            Some(("mcp__test".to_string(), "lookup".to_string()))
        );
        assert!(wire.body().get("authorization").is_none());
    }

    #[test]
    fn r08_fallible_builder_consumes_sdk_body_and_rejects_target_drift() {
        let input = compat(json!({
            "model": "client-model",
            "messages": [{"role": "user", "content": "hello"}],
            "temperature": 0.25
        }));
        let (node, wire) = build_v3_provider_req_outbound_08_wire_from_compat_06(
            input,
            "r08-public",
            provider_target(),
            Some(V3ResponsesStreamIntent::Json),
        )
        .expect("typed fallible builder");
        assert_eq!(node.provider_wire(), Some(&wire));
        assert_eq!(wire.request_id(), "r08-public");
        assert_eq!(wire.body()["temperature"], 0.25);

        let input = compat(json!({
            "model": "client-model",
            "messages": [{"role": "user", "content": "hello"}]
        }));
        let mut drifted = provider_target();
        drifted.wire_model = "drifted-model".to_string();
        let error = build_v3_provider_req_outbound_08_wire_from_compat_06(
            input,
            "r08-drift",
            drifted,
            None,
        )
        .expect_err("selected target drift must fail");
        assert!(error.to_string().contains("wire model"), "{error}");
    }

    #[test]
    fn r08_invalid_stream_flag_is_typed_failure_without_wire_side_output() {
        let input = compat(json!({
            "model": "client-model",
            "messages": [{"role": "user", "content": "hello"}],
            "stream": "yes"
        }));
        let error = build_v3_provider_req_outbound_08_wire_from_compat_06(
            input,
            "r08-invalid",
            provider_target(),
            None,
        )
        .expect_err("non-boolean stream must fail in Provider12");
        assert!(matches!(
            error,
            V3ProviderReqOutbound08Error::Provider(V3ProviderError::InvalidStreamIntent { request_id })
                if request_id == "r08-invalid"
        ));
    }

    #[test]
    fn r08_public_builder_propagates_typed_sdk_wire_failure() {
        let input = compat(json!({
            "model": "client-model",
            "messages": [{"role": "user", "content": "hello"}],
            "stream": "yes"
        }));
        let error = build_v3_provider_req_outbound_08_wire_from_compat_06(
            input,
            "r08-public-invalid",
            provider_target(),
            None,
        )
        .expect_err("public builder must preserve the typed Provider12 failure");
        assert!(matches!(
            error,
            V3ProviderReqOutbound08Error::Provider(V3ProviderError::InvalidStreamIntent {
                request_id
            }) if request_id == "r08-public-invalid"
        ));
    }
}
