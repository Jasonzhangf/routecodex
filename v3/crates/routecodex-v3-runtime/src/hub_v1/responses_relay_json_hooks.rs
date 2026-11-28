use super::*;
use serde_json::Value;

pub(crate) struct V3ResponsesRelayJsonResponseHookInput<'a> {
    pub(crate) session_id: &'a str,
    pub(crate) request_id: &'a str,
    pub(crate) provider_value: &'a Value,
    pub(crate) provider_semantic_body: &'a Value,
    pub(crate) manifest: &'a V3Config05ManifestPublished,
    pub(crate) server_id: &'a str,
    pub(crate) provider_id: Option<&'a str>,
    pub(crate) interface_id: Option<&'a str>,
    pub(crate) expected_model_id: &'a str,
    pub(crate) provider_protocol: V3HubProviderWireProtocol,
    pub(crate) source_provider_protocol: V3HubProviderWireProtocol,
    pub(crate) namespace_registry:
        &'a provider_compat_core::namespace_tools::NamespaceToolIdentityRegistry,
    pub(crate) provider_response_transport_intent: V3HubTransportIntent,
    pub(crate) compatibility_profile: Option<&'a str>,
    pub(crate) opencode_zen_tcm_bridge:
        Option<&'a provider_compat_core::opencode_zen_tcm::OpencodeZenTcmBridgeBinding>,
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

    struct SharedResponseState {
        provider_protocol: V3HubProviderWireProtocol,
        source_provider_protocol: V3HubProviderWireProtocol,
        provider_semantic_body: Value,
        request_id: String,
        namespace_registry: provider_compat_core::namespace_tools::NamespaceToolIdentityRegistry,
        memory_raw_capture: routecodex_v3_config::V3MemoryRawCaptureManifest,
        profile: super::V3ProviderCompatProfileId,
        response_hook_profile: super::resp_chat_process_03_governed::V3HubRelayResponseHookProfile,
        hooks: super::resp_chat_process_03_governed::V3HubRelayResponseHookRegistry,
        resp01: Option<super::V3ProviderRespInbound01Raw>,
        compat: Option<super::ProviderRespCompat02ProviderCompat>,
        resp02: Option<super::V3HubRespInbound02Normalized>,
        resp03: Option<super::resp_chat_process_03_governed::V3HubRespChatProcess03Governed>,
        resp05: Option<super::resp_outbound_05_client_semantic::V3HubRespOutbound05ClientSemantic>,
        has_source_summary: bool,
        tool_calls: Vec<super::V3HubResponseToolCall>,
        trace: Vec<&'static str>,
        typed_error: Option<V3ResponsesRelayRuntimeError>,
    }

    struct GraphNodeOp<F> {
        name: &'static str,
        execute_fn: std::sync::Mutex<Option<F>>,
    }

    impl<F> pipeline_runtime::Operator for GraphNodeOp<F>
    where
        F: FnOnce(Value) -> Result<Value, String> + Send,
    {
        fn name(&self) -> &'static str {
            self.name
        }
        fn version(&self) -> &'static str {
            "1"
        }
        fn input_type(&self) -> pipeline_runtime::ValueType {
            pipeline_runtime::ValueType::Object
        }
        fn output_type(&self) -> pipeline_runtime::ValueType {
            pipeline_runtime::ValueType::Object
        }
        fn execute(
            &self,
            payload: Value,
            _: &pipeline_runtime::OperatorContext,
        ) -> Result<Value, String> {
            let fn_once = self
                .execute_fn
                .lock()
                .map_err(|_| "response graph operator lock poisoned".to_string())?
                .take()
                .ok_or_else(|| "response graph operator already consumed".to_string())?;
            fn_once(payload)
        }
    }

    let state = std::sync::Arc::new(std::sync::Mutex::new(SharedResponseState {
        provider_protocol: input.provider_protocol,
        source_provider_protocol: input.source_provider_protocol,
        provider_semantic_body: input.provider_semantic_body.clone(),
        request_id: input.request_id.to_string(),
        namespace_registry: input.namespace_registry.clone(),
        memory_raw_capture: input.manifest.memory_raw_capture.clone(),
        profile,
        response_hook_profile,
        hooks: compile_v3_hub_relay_response_hooks(),
        resp01: Some(resp01),
        compat: None,
        resp02: None,
        resp03: None,
        resp05: None,
        has_source_summary: false,
        tool_calls: Vec::new(),
        trace: vec!["V3ProviderRespInbound01Raw"],
        typed_error: None,
    }));

    let s1 = std::sync::Arc::clone(&state);
    let s2 = std::sync::Arc::clone(&state);
    let s3 = std::sync::Arc::clone(&state);
    let s4 = std::sync::Arc::clone(&state);
    let s5 = std::sync::Arc::clone(&state);

    let operators: Vec<Box<dyn pipeline_runtime::Operator>> = vec![
        Box::new(GraphNodeOp {
            name: "routecodex.v3.operation.adjust_provider_private_response",
            execute_fn: std::sync::Mutex::new(Some(move |payload: Value| {
                let mut guard = s1
                    .lock()
                    .map_err(|_| "response state poisoned".to_string())?;
                let mut resp01 = guard
                    .resp01
                    .take()
                    .ok_or_else(|| "resp01 missing".to_string())?;
                resp01.payload = super::V3HubResponsePayload(std::sync::Arc::new(payload));
                let profile = guard.profile.clone();
                let compat_payload =
                    match super::provider_resp_compat_02_provider_compat::apply_v3_provider_resp_compat(
                        &resp01,
                        &profile,
                    ) {
                        Ok(value) => value,
                        Err(err) => {
                            let msg = err.reason.clone();
                            guard.typed_error = Some(V3ResponsesRelayRuntimeError::from(
                                super::classify_v3_provider_compat_error(
                                    "response",
                                    &profile,
                                    err.reason,
                                ),
                            ));
                            return Err(msg);
                        }
                    };
                resp01.payload =
                    super::V3HubResponsePayload(std::sync::Arc::new(compat_payload.clone()));
                guard.compat = Some(super::ProviderRespCompat02ProviderCompat {
                    previous: resp01,
                    profile,
                });
                guard.trace.push("ProviderRespCompat02ProviderCompat");
                Ok(compat_payload)
            })),
        }),
        Box::new(GraphNodeOp {
            name: "routecodex.v3.operation.normalize_provider_response",
            execute_fn: std::sync::Mutex::new(Some(move |_payload: Value| {
                let mut guard = s2
                    .lock()
                    .map_err(|_| "response state poisoned".to_string())?;
                let compat = guard
                    .compat
                    .take()
                    .ok_or_else(|| "compat missing".to_string())?;
                let mut resp02 =
                    match super::resp_inbound_02_normalized::normalize_provider_response_with_context(
                        compat, None,
                    ) {
                        Ok(resp02) => resp02,
                        Err(err) => {
                            guard.typed_error = Some(V3ResponsesRelayRuntimeError::Response(
                                super::V3HubRelayResponseError::ProviderProtocolResponseMalformed {
                                    protocol: "response",
                                    reason: "provider response normalization failed",
                                },
                            ));
                            return Err(err);
                        }
                    };
                if guard.provider_protocol == V3HubProviderWireProtocol::Gemini {
                    let request_id = guard.request_id.clone();
                    if let Err(err) = resp02.normalize_gemini_business_response(&request_id) {
                        guard.typed_error = Some(V3ResponsesRelayRuntimeError::Response(
                            super::V3HubRelayResponseError::ProviderProtocolResponseMalformed {
                                protocol: "Gemini",
                                reason: "gemini response normalization failed",
                            },
                        ));
                        return Err(err);
                    }
                }
                guard.has_source_summary =
                    super::resp_chat_process_03_governed::has_v3_source_explicit_nonempty_summary(
                        resp02.provider_payload(),
                    );
                if guard.provider_protocol == V3HubProviderWireProtocol::OpenAiChat {
                    let converted =
                        match build_v3_responses_provider_response_from_openai_chat_payload(
                            resp02.provider_payload(),
                            &guard.provider_semantic_body,
                        ) {
                            Ok(val) => val,
                            Err(err) => {
                                let msg = err.to_string();
                                guard.typed_error = Some(err);
                                return Err(msg);
                            }
                        };
                    let doc = match normalize_v3_responses_json_document(&converted, "OpenAI Chat")
                    {
                        Ok(doc) => doc,
                        Err(err) => {
                            let msg = err.to_string();
                            guard.typed_error = Some(err);
                            return Err(msg);
                        }
                    };
                    resp02.set_responses_semantic_payload(doc);
                }
                let out_payload = resp02.provider_payload().as_ref().clone();
                guard.resp02 = Some(resp02);
                guard.trace.push("V3HubRespInbound02Normalized");
                Ok(out_payload)
            })),
        }),
        Box::new(GraphNodeOp {
            name: "routecodex.v3.operation.govern_chat_response",
            execute_fn: std::sync::Mutex::new(Some(move |_payload: Value| {
                let mut guard = s3
                    .lock()
                    .map_err(|_| "response state poisoned".to_string())?;
                let resp02 = guard
                    .resp02
                    .take()
                    .ok_or_else(|| "resp02 missing".to_string())?;
                let resp03 = match guard.hooks.govern(resp02, &guard.response_hook_profile) {
                    Ok(resp03) => resp03,
                    Err(V3HubRelayResponseError::GovernedAttemptEmpty) => {
                        let err = super::empty_provider_attempt_failure(guard.provider_protocol);
                        let msg = err.to_string();
                        guard.typed_error = Some(err);
                        return Err(msg);
                    }
                    Err(error) => {
                        let err = V3ResponsesRelayRuntimeError::from(error);
                        let msg = err.to_string();
                        guard.typed_error = Some(err);
                        return Err(msg);
                    }
                };
                guard.trace.push("V3HubRespChatProcess03Governed");
                let mut resp03 = resp03.into_governed();
                guard.tool_calls = resp03.tool_calls.clone();
                if guard.source_provider_protocol == V3HubProviderWireProtocol::Gemini {
                    super::gemini_responses_codec::restore_gemini_tool_kinds(
                        std::sync::Arc::make_mut(resp03.previous.provider_payload_mut()),
                        &guard.namespace_registry,
                    );
                }
                super::request_outbound_mcp_names::restore_responses_mcp_tool_identities(
                    std::sync::Arc::make_mut(resp03.previous.provider_payload_mut()),
                    &guard.namespace_registry.restore_identities(),
                );
                super::resp_chat_process_codex_integer_values::normalize_v3_codex_integer_tool_values_at_resp03(
                    &guard.provider_semantic_body,
                    std::sync::Arc::make_mut(resp03.previous.provider_payload_mut()),
                );
                let out_payload = resp03.provider_payload().clone();
                guard.resp03 = Some(resp03);
                Ok(out_payload)
            })),
        }),
        Box::new(GraphNodeOp {
            name: "routecodex.v3.operation.inverse_project_client_response",
            execute_fn: std::sync::Mutex::new(Some(move |payload: Value| {
                let mut guard = s4
                    .lock()
                    .map_err(|_| "response state poisoned".to_string())?;
                let resp03 = guard
                    .resp03
                    .take()
                    .ok_or_else(|| "resp03 missing".to_string())?;
                let projected = project_v3_responses_client_completed_response(&payload);
                guard.resp05 = Some(
                    super::resp_outbound_05_client_semantic::build_v3_hub_resp_outbound_05_from_v3_hub_resp_chat_process_03_with_client_payload(
                        resp03,
                        projected.clone(),
                    ),
                );
                guard.trace.push("V3HubRespOutbound05ClientSemantic");
                Ok(projected)
            })),
        }),
        Box::new(GraphNodeOp {
            name: "routecodex.v3.operation.frame_committed_client_response",
            execute_fn: std::sync::Mutex::new(Some(move |mut payload: Value| {
                let mut guard = s5
                    .lock()
                    .map_err(|_| "response state poisoned".to_string())?;
                let _resp05 = guard
                    .resp05
                    .take()
                    .ok_or_else(|| "resp05 missing".to_string())?;
                let memory_raw_capture = guard.memory_raw_capture.clone();
                let request_id = guard.request_id.clone();
                crate::direct_response_hooks::apply_v3_memory_raw_capture_json_payload_with_config(
                    &mut payload,
                    &memory_raw_capture,
                    &request_id,
                );
                guard.trace.push("V3ServerRespOutbound06ClientFrame");
                Ok(payload)
            })),
        }),
    ];

    let graph_result = crate::operation_runner::run_precompiled_response_graph(
        normalized_provider_value,
        operators,
    );
    let mut guard = state.lock().map_err(|_| {
        V3ResponsesRelayRuntimeError::Target("response graph state poisoned".to_string())
    })?;
    trace.extend(guard.trace.iter().copied());
    match graph_result {
        Ok(client_payload) => Ok((
            client_payload,
            super::resp_chat_process_03_governed::V3ChatProcessGovernedFacts {
                tool_calls: std::mem::take(&mut guard.tool_calls),
                has_source_summary: guard.has_source_summary,
            },
        )),
        Err(error) => {
            if let Some(typed) = guard.typed_error.take() {
                Err(typed)
            } else {
                Err(V3ResponsesRelayRuntimeError::Target(error.to_string()))
            }
        }
    }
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
