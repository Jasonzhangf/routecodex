use super::*;
use serde_json::Value;

pub(crate) struct V3ResponsesRelayJsonResponseHookInput<'a> {
    pub(crate) session_id: &'a str,
    pub(crate) request_id: &'a str,
    pub(crate) provider_value: &'a Value,
    pub(crate) provider_semantic_body: &'a Value,
    pub(crate) manifest: &'a V3Config05ManifestPublished,
    pub(crate) server_id: &'a str,
    pub(crate) provider_protocol: V3HubProviderWireProtocol,
    pub(crate) source_provider_protocol: V3HubProviderWireProtocol,
    pub(crate) namespace_registry:
        &'a provider_compat_core::namespace_tools::NamespaceToolIdentityRegistry,
    pub(crate) provider_response_transport_intent: V3HubTransportIntent,
    pub(crate) compatibility_profile: Option<&'a str>,
    pub(crate) opencode_zen_tcm_bridge:
        Option<&'a provider_compat_core::opencode_zen_tcm::OpencodeZenTcmBridgeBinding>,
    pub(crate) restore_plan:
        Option<&'a crate::hub_v1::provider_req_compat_06_provider_compat::V3CompatRestorePlan>,
    pub(crate) custom_tool_function_binding:
        Option<&'a provider_compat_core::CustomToolFunctionBinding>,
    /// 请求侧 VR 路由决策算好的"保留响应密文"标记（仅 gpt 模型 + 单一 provider
    /// 候选时为 true），响应侧 Resp03 只消费此结果，不重复判定。
    pub(crate) retain_response_cipher: bool,
    pub(crate) tool_thinking_enabled: bool,
    pub(crate) tool_thinking_turn_context: &'a V3ToolThinkingTurnContext,
}

/// Compatibility entry for callers that do not need refill facts. The typed
/// invocation source stays `Client`; Runtime-launched refills call the
/// `_with_invocation_source` owner directly.
#[cfg(test)]
pub(crate) fn run_json_response_hooks(
    input: V3ResponsesRelayJsonResponseHookInput<'_>,
    trace: &mut Vec<&'static str>,
) -> Result<
    (
        Value,
        super::resp_chat_process_03_governed::V3ChatProcessGovernedFacts,
    ),
    V3ResponsesRelayRuntimeError,
> {
    run_json_response_hooks_with_invocation_source(input, V3HubInvocationSource::Client, trace)
}

pub(crate) fn run_json_response_hooks_with_invocation_source(
    input: V3ResponsesRelayJsonResponseHookInput<'_>,
    invocation_source: V3HubInvocationSource,
    trace: &mut Vec<&'static str>,
) -> Result<
    (
        Value,
        super::resp_chat_process_03_governed::V3ChatProcessGovernedFacts,
    ),
    V3ResponsesRelayRuntimeError,
> {
    let normalized_provider_value = match input.provider_protocol {
        V3HubProviderWireProtocol::Responses => {
            normalize_v3_responses_json_document(input.provider_value, "Responses")?
        }
        V3HubProviderWireProtocol::OpenAiChat => {
            normalize_v3_openai_chat_json_document(input.provider_value)?
        }
        _ => input.provider_value.clone(),
    };
    // `provider_protocol` stays the canonical semantic protocol so ProviderRespCompat02
    // and normalization keep their existing meaning. The raw wire protocol is carried
    // separately as a typed witness that only the Resp03 source-provenance gate reads.
    let raw_context = V3ProviderRespInbound01RawContext::new(
        V3HubEntryProtocol::Responses,
        input.provider_protocol,
        V3HubExecutionMode::Relay,
        invocation_source,
        input.provider_response_transport_intent,
    )
    .with_source_provider_protocol(input.source_provider_protocol)
    .with_compatibility_profile(input.compatibility_profile)
    .with_restore_plan(input.restore_plan.cloned())
    .with_opencode_zen_tcm_bridge(input.opencode_zen_tcm_bridge.cloned())
    .with_custom_tool_function_binding(input.custom_tool_function_binding.cloned());
    let resp01 = build_v3_provider_resp_inbound_01_raw_with_compat_profile(
        normalized_provider_value.clone(),
        raw_context,
    );
    let profile = resp01.compatibility_profile.clone();
    let response_hook_profile = responses_relay_response_hook_profile(
        input.manifest,
        input.server_id,
        input.session_id,
        input.request_id,
        input.retain_response_cipher,
        input.tool_thinking_enabled,
        input.tool_thinking_turn_context,
    )
    .with_complete_provider_attempt(true)
    .with_serialized_tool_context(
        super::resp_chat_process_03_governed::V3HubRelaySerializedToolContext::from_registry(
            input.namespace_registry,
        ),
    );

    trace.push("V3ProviderRespInbound01Raw");
    let _ = profile;
    let hooks = compile_v3_hub_relay_response_hooks();
    let provider_protocol = input.provider_protocol;
    let source_provider_protocol = input.source_provider_protocol;
    let provider_semantic_body = input.provider_semantic_body.clone();
    let provider_semantic_body_gov = input.provider_semantic_body.clone();
    let request_id = input.request_id.to_string();
    let namespace_registry = input.namespace_registry.clone();
    let memory_raw_capture = input.manifest.memory_raw_capture.clone();
    let frame_request_id = request_id.clone();
    let shared_facts = std::sync::Arc::new(std::sync::Mutex::new((
        Vec::<super::V3HubResponseToolCall>::new(),
        false,
    )));
    let facts_norm = std::sync::Arc::clone(&shared_facts);
    let facts_gov = std::sync::Arc::clone(&shared_facts);

    let client_payload = super::relay_runtime_core::run_v3_relay_response_json_graph(
        super::relay_runtime_core::V3RelayResponseGraphInput::Raw(resp01),
        trace,
        move |compat, _| {
            let compat = compat.ok_or_else(|| {
                V3ResponsesRelayRuntimeError::Target("compat missing".to_string())
            })?;
            let mut resp02 =
                super::resp_inbound_02_normalized::normalize_provider_response_with_context(
                    compat, None,
                )
                .map_err(|_| {
                    V3ResponsesRelayRuntimeError::Response(
                        super::V3HubRelayResponseError::ProviderProtocolResponseMalformed {
                            protocol: "response",
                            reason: "provider response normalization failed",
                        },
                    )
                })?;
            if provider_protocol == V3HubProviderWireProtocol::Gemini {
                resp02
                    .normalize_gemini_business_response(&request_id)
                    .map_err(|_| {
                        V3ResponsesRelayRuntimeError::Response(
                            super::V3HubRelayResponseError::ProviderProtocolResponseMalformed {
                                protocol: "Gemini",
                                reason: "gemini response normalization failed",
                            },
                        )
                    })?;
            }
            let has_source_summary =
                super::resp_chat_process_03_governed::has_v3_source_explicit_nonempty_summary(
                    resp02.provider_payload(),
                );
            if let Ok(mut f) = facts_norm.lock() {
                f.1 = has_source_summary;
            }
            if provider_protocol == V3HubProviderWireProtocol::OpenAiChat {
                let converted = build_v3_responses_provider_response_from_openai_chat_payload(
                    resp02.provider_payload(),
                    &provider_semantic_body,
                )?;
                let doc = normalize_v3_responses_json_document(&converted, "OpenAI Chat")?;
                resp02.set_responses_semantic_payload(doc);
            }
            Ok(resp02)
        },
        move |resp02| {
            let resp03 = match hooks.govern(resp02, &response_hook_profile) {
                Ok(resp03) => resp03,
                Err(V3HubRelayResponseError::GovernedAttemptEmpty) => {
                    return Err(super::empty_provider_attempt_failure(provider_protocol));
                }
                Err(error) => {
                    return Err(V3ResponsesRelayRuntimeError::from(error));
                }
            };
            let mut resp03 = resp03.into_governed();
            if let Ok(mut f) = facts_gov.lock() {
                f.0 = resp03.tool_calls.clone();
            }
            if source_provider_protocol == V3HubProviderWireProtocol::Gemini {
                super::gemini_responses_codec::restore_gemini_tool_kinds(
                    std::sync::Arc::make_mut(resp03.previous.provider_payload_mut()),
                    &namespace_registry,
                );
            }
            super::request_outbound_mcp_names::restore_responses_mcp_tool_identities(
                std::sync::Arc::make_mut(resp03.previous.provider_payload_mut()),
                &namespace_registry.restore_identities(),
            );
            super::resp_chat_process_codex_integer_values::normalize_v3_codex_integer_tool_values_at_resp03(
                &provider_semantic_body_gov,
                std::sync::Arc::make_mut(resp03.previous.provider_payload_mut()),
            );
            Ok(resp03)
        },
        move |resp03, payload| {
            let resp05 = match super::responses_sse_tree::V3ResponsesJsonDocument::from_json(&payload)
            {
                Ok(tree) => {
                    super::resp_outbound_05_client_semantic::build_v3_hub_resp_outbound_05_from_v3_responses_semantic_tree(
                        resp03,
                        &tree,
                        project_v3_responses_client_completed_response,
                    )
                }
                Err(_) => {
                    let projected = project_v3_responses_client_completed_response(&payload);
                    super::resp_outbound_05_client_semantic::build_v3_hub_resp_outbound_05_from_v3_hub_resp_chat_process_03_with_client_payload(
                        resp03,
                        projected,
                    )
                }
            };
            Ok(resp05)
        },
        move |mut payload| {
            crate::direct_response_hooks::apply_v3_memory_raw_capture_json_payload_with_config(
                &mut payload,
                &memory_raw_capture,
                &frame_request_id,
            );
            Ok(payload)
        },
        V3ResponsesRelayRuntimeError::from,
        V3ResponsesRelayRuntimeError::Target,
    )?;
    let (tool_calls, has_source_summary) = shared_facts
        .lock()
        .map(|mut f| (std::mem::take(&mut f.0), f.1))
        .unwrap_or_default();
    Ok((
        client_payload,
        super::resp_chat_process_03_governed::V3ChatProcessGovernedFacts {
            tool_calls,
            has_source_summary,
        },
    ))
}

fn normalize_v3_responses_json_document(
    value: &Value,
    protocol: &'static str,
) -> Result<Value, V3ResponsesRelayRuntimeError> {
    V3ResponsesJsonDocument::from_json(value)
        .map_err(|_| {
            V3ResponsesRelayRuntimeError::Response(
                V3HubRelayResponseError::ProviderProtocolResponseMalformed {
                    protocol,
                    reason: "typed JSON document is malformed",
                },
            )
        })
        .map(|document| document.to_normalized_value())
}

fn normalize_v3_openai_chat_json_document(
    value: &Value,
) -> Result<Value, V3ResponsesRelayRuntimeError> {
    V3OpenAiChatJsonDocument::from_json(value)
        .map_err(|_| {
            V3ResponsesRelayRuntimeError::Response(
                V3HubRelayResponseError::ProviderProtocolResponseMalformed {
                    protocol: "OpenAI Chat",
                    reason: "typed JSON document is malformed",
                },
            )
        })
        .map(|document| document.to_normalized_value())
}

pub(crate) fn responses_relay_request_hook_profile(
    manifest: &V3Config05ManifestPublished,
    server_id: &str,
) -> V3HubRequestHookProfile {
    let tool_thinking_enabled = v3_tool_thinking_enabled_for_server(manifest, server_id);
    let base = if tool_thinking_enabled || manifest.memory_raw_capture.enabled {
        V3HubRequestHookProfile::enabled().with_tool_thinking_enabled(tool_thinking_enabled)
    } else {
        V3HubRequestHookProfile::disabled()
    };
    base.with_memory_raw_capture_enabled(manifest.memory_raw_capture.enabled)
}

pub(crate) fn responses_relay_response_hook_profile(
    _manifest: &V3Config05ManifestPublished,
    _server_id: &str,
    _session_id: &str,
    _request_id: &str,
    retain_response_cipher: bool,
    tool_thinking_enabled: bool,
    tool_thinking_turn_context: &V3ToolThinkingTurnContext,
) -> V3HubRelayResponseHookProfile {
    V3HubRelayResponseHookProfile::empty()
        .with_retain_response_cipher(retain_response_cipher)
        .with_tool_thinking_enabled(tool_thinking_enabled)
        .with_tool_thinking_turn_context(tool_thinking_turn_context)
}
