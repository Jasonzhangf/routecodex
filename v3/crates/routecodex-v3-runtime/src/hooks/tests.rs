use super::*;
use crate::{
    V3DirectRequestKeyEdits, V3DirectRequestKeyKind, V3DirectRequestKeyMount,
    V3DirectRequestKeyView,
};
use routecodex_v3_config::{
    V3ProviderRequestCleanupAuthoringConfig, V3ResponsesTransportKind, V3RouteTargetKind,
};
use routecodex_v3_error::{build_v3_error_01_source_raised, V3ExternalErrorKind};
use routecodex_v3_provider_responses::{V3ProviderHttpFailure, V3ProviderResponseHeader};
use routecodex_v3_target::{V3Target10ConcreteProviderSelected, V3TargetCandidate};
use routecodex_v3_virtual_router::V3Router07OpaqueTargetHitOnce;
use serde_json::json;
use std::collections::BTreeSet;

fn request_key_notify(_view: &V3DirectRequestKeyView) {}

fn provider_error_source_for_test(
    stage: &'static str,
    error: V3ProviderError,
) -> routecodex_v3_error::V3Error01SourceRaised {
    let message = error.to_string();
    let source = build_v3_provider_error_source(stage, error)
        .expect("provider error source must execute Error01 successfully");
    assert_eq!(source.message, message);
    source
}

#[test]
fn websocket_provider_event_403_keeps_its_account_classification() {
    let source = provider_error_source_for_test(
        "V3Transport13ResponsesHttpRequest",
        V3ProviderError::WebSocketProviderEvent {
            request_id: "request-ws".to_owned(),
            provider_id: "provider-ws".to_owned(),
            status: Some(403),
            code: Some("account_disabled".to_owned()),
            message: "account disabled".to_owned(),
        },
    );
    let external = source.external_error.as_ref().unwrap();
    assert_eq!(external.status, Some(403));
    assert_eq!(external.provider_http_status(), None);
    let classified = routecodex_v3_error::build_v3_error_02_classified_from_v3_error_01(source);
    let action =
        routecodex_v3_error::build_v3_provider_failure_action_from_v3_error_02(&classified);
    assert_eq!(
        action.recovery,
        routecodex_v3_error::V3ProviderRecoveryKind::IrrecoverableGlobalCooldown
    );
    assert_eq!(action.failure_fingerprint.unwrap().http_status, 401);
}

fn direct_system_wire_mount(
    _view: &V3DirectRequestKeyView,
    edits: &mut V3DirectRequestKeyEdits,
) -> Result<(), String> {
    edits.system_append = Some("direct system hook".to_owned());
    Ok(())
}

fn direct_tools_wire_mount(
    _view: &V3DirectRequestKeyView,
    edits: &mut V3DirectRequestKeyEdits,
) -> Result<(), String> {
    edits.tool_description_append = Some("direct tools hook".to_owned());
    Ok(())
}

fn direct_developer_wire_mount(
    _view: &V3DirectRequestKeyView,
    edits: &mut V3DirectRequestKeyEdits,
) -> Result<(), String> {
    edits.developer_append = Some("direct developer hook".to_owned());
    Ok(())
}

fn direct_policy_with_models(
    client_model: &str,
    canonical_model: &str,
    wire_model: &str,
) -> V3ResponsesDirect11Policy {
    V3ResponsesDirect11Policy {
        target: V3Target10ConcreteProviderSelected {
            occurrence: routecodex_v3_target::V3TargetOccurrence {
                pool_id: "default".into(),
                tier_index: 0,
                plan_index: 0,
            },
            active_selection: None,
            account_rotation: None,
            selected_via_auto_cooldown_revival: false,
            route: V3Router07OpaqueTargetHitOnce {
                server_id: "direct-model-binding".to_string(),
                routing_group_id: "direct-model-binding".to_string(),
                pool_id: "default".to_string(),
                route_classification_reason: "direct:model-binding".to_string(),
                target_index: 0,
                target_kind: V3RouteTargetKind::ProviderModel,
                target_id: None,
                target_plan: Vec::new(),
                request_client_model: Some(client_model.to_string()),
                request_capabilities: BTreeSet::from(["text".to_string()]),
                request_input_tokens: 1,
                estimated_history_turns: None,
                is_compaction: false,
                hit_count: 1,
            },
            candidate: V3TargetCandidate {
                provider_id: "selected-provider".to_string(),
                provider_type: "responses".to_string(),
                interface_id: "default".to_string(),
                auth_alias: "primary".to_string(),
                model_id: canonical_model.to_string(),
                wire_model: wire_model.to_string(),
                visible_model_ids: vec![client_model.to_string()],
                model_capabilities: vec!["text".to_string()],
                web_search_execution_mode: routecodex_v3_config::V3WebSearchExecutionMode::None,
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
                is_local: false,
                supply_kind: routecodex_v3_config::V3ProviderSupplyKind::QuotaPool,
                cache_stable: true,
                concurrency_wait_until_slot: false,
                concurrency_backoff_ladder_ms: None,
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
                path: vec!["selected-provider".to_string()],
            },
            candidate_count: 1,
            unavailable_candidates: Vec::new(),
            attempts: 1,
            default_floor_protected: false,
        },
        request_id: "req-direct-model-binding".to_string(),
        request_purpose: crate::nodes::V3RequestPurpose::Conversation,
        request_body: json!({"model": client_model, "input": "hello"}),
    }
}

#[test]
fn responses_direct_static_hooks_are_registered() {
    let registry = register_responses_direct_hooks();
    for hook in [
        "ResponsesDirectRouteHook",
        "ResponsesDirectRequestProjectionHook",
        "ResponsesDirectProviderTransportHook",
        "ResponsesDirectResponseProjectionHook",
        "ResponsesDirectErrorHook",
    ] {
        assert!(registry.require_hook(hook), "{hook}");
    }
}

#[test]
fn direct_source_boundary_preserves_err01_operator_fault() {
    let fault = crate::provider_failure_runtime_policy::V3RelayErrorOperatorFault {
        policy_failure: Box::new(build_v3_error_01_source_raised(
            V3ErrorSourceKind::RuntimeFailure,
            "V3Error01SourceRaised",
            "err01_source_operator_sdk_failure",
            "seeded Err01 failure",
        )),
        original_source: Some(Box::new(build_v3_error_01_source_raised(
            V3ErrorSourceKind::RuntimeFailure,
            "V3Provider12ResponsesWirePayload",
            "seeded_original_source",
            "seeded original source",
        ))),
    };
    let result: V3DirectSourceResult<()> = Err(Err(fault.clone()));

    assert!(matches!(result, Err(Err(f)) if f == fault));
}

#[test]
fn direct_source_boundary_preserves_sdk_source() {
    let (_, source) = crate::provider_failure_runtime_policy::raise_v3_source_via_err01(
        V3ErrorSourceKind::RuntimeFailure,
        "V3DirectRequestKeyHook",
        "direct_source_boundary_test",
        "seeded SDK source",
        V3Err01SourceInput::Internal(V3InternalErrorCode::V3Provider12ResponsesWirePayload),
    )
    .expect("real Error01 SDK must raise an Internal source");
    let result: V3DirectSourceResult<()> = Err(Ok(source.clone()));

    assert!(matches!(result, Err(Ok(s)) if s == source));
    assert_eq!(
        source
            .internal_error
            .as_ref()
            .map(|internal| internal.internal_code),
        Some("500-150")
    );
}

#[test]
fn responses_direct_error_hook_runs_sdk_02_through_05_and_returns_decision_projection() {
    let registry = register_responses_direct_hooks();
    let source = build_v3_error_01_source_raised(
        V3ErrorSourceKind::ProviderFailure,
        "V3Transport13ResponsesHttpRequest",
        "provider_transport_error",
        "provider connection failed",
    );
    let (projection, decision) = registry
        .run_error(source, V3ErrorActionScope::None, 0, false)
        .expect("registered Error hook must execute SDK Error02 through Error05");

    assert_eq!(
        decision.action,
        routecodex_v3_error::V3Error05ExecutionAction::ProjectTerminal
    );
    assert_eq!(projection, serde_json::to_value(&decision).unwrap());
}

#[test]
fn direct_request_projection_binds_selected_wire_model_before_provider_wire() {
    let registry = register_responses_direct_hooks();
    let policy = direct_policy_with_models(
        "client-route-alias",
        "canonical-provider-model",
        "provider-wire-model",
    );

    let request = registry
        .run_provider_request(
            &policy,
            &crate::projection_drop_log::V3ProjectionDropContext::disabled(),
            true,
            None,
        )
        .expect("route-selected direct model must bind before Provider12");

    assert_eq!(request.transport.body()["model"], "provider-wire-model");
    assert_ne!(request.transport.body()["model"], "client-route-alias");
}

#[test]
fn direct_responses_projection_normalizes_non_assistant_text_parts() {
    let mut policy = direct_policy_with_models(
        "client-route-alias",
        "canonical-provider-model",
        "provider-wire-model",
    );
    policy.request_body = json!({
        "model": "client-route-alias",
        "input": [{
            "type": "message",
            "role": "system",
            "content": [{"type": "text", "text": "system guidance"}]
        }]
    });

    let wire = responses_direct_request_projection_hook(&policy)
        .expect("Direct Responses projection must normalize provider content types");
    assert_eq!(wire.body()["input"][0]["content"][0]["type"], "input_text");
}

#[test]
fn direct_responses_projection_reprojects_chat_messages_back_to_responses_input() {
    let mut policy = direct_policy_with_models(
        "client-route-alias",
        "canonical-provider-model",
        "provider-wire-model",
    );
    policy.request_body = json!({
        "model": "provider-wire-model",
        "messages": [{"role": "user", "content": "hello"}],
        "tools": [{
            "type": "function",
            "name": "mcp__mcpx__workspace",
            "description": "List workspaces",
            "parameters": {"type": "object"}
        }]
    });

    let wire = responses_direct_request_projection_hook(&policy)
        .expect("Responses provider must not receive Chat messages on /v1/responses");
    let body = wire.body();
    assert!(
        body.get("messages").is_none(),
        "Chat messages leaked: {body}"
    );
    assert_eq!(body["input"][0]["role"], "user");
    assert_eq!(body["input"][0]["content"][0]["text"], "hello");
}

#[test]
fn direct_responses_preserves_native_tools_without_search_capability() {
    let mut policy = direct_policy_with_models("client", "canonical", "wire");
    policy.request_body = json!({
        "model": "client",
        "messages": [{"role": "user", "content": "hello"}],
        "tools": [
            {"type": "web_search"},
            {"type": "function", "name": "lookup", "parameters": {"type": "object"}}
        ],
        "tool_choice": {"type": "web_search"}
    });
    let wire = responses_direct_request_projection_hook(&policy).unwrap();
    assert_eq!(wire.body()["tools"].as_array().unwrap().len(), 2);
    assert_eq!(wire.body()["tools"][0]["type"], "web_search");
    assert_eq!(wire.body()["tools"][1]["name"], "lookup");
    assert_eq!(wire.body()["tool_choice"]["type"], "web_search");

    policy
        .target
        .candidate
        .model_capabilities
        .push("web_search".to_string());
    let hosted_wire = responses_direct_request_projection_hook(&policy).unwrap();
    assert_eq!(hosted_wire.body()["tools"].as_array().unwrap().len(), 2);
    assert_eq!(hosted_wire.body()["tool_choice"]["type"], "web_search");
    assert_eq!(wire.body(), hosted_wire.body());
}

#[test]
fn direct_hook_registry_mounts_request_key_catalog_at_runtime() {
    let mut policy = direct_policy_with_models(
        "client-route-alias",
        "canonical-provider-model",
        "provider-wire-model",
    );
    policy.request_body = json!({
        "model":"client-route-alias",
        "instructions":"base system",
        "input":"hello",
        "tools":[]
    });
    let catalog = V3DirectRequestKeyHookCatalog::new(
        V3DirectRequestKeyMount {
            key: V3DirectRequestKeyKind::System,
            notify: request_key_notify,
            rewrite: direct_system_wire_mount,
        },
        V3DirectRequestKeyMount {
            key: V3DirectRequestKeyKind::Developer,
            notify: request_key_notify,
            rewrite: |_, _| Ok(()),
        },
        V3DirectRequestKeyMount {
            key: V3DirectRequestKeyKind::Tools,
            notify: request_key_notify,
            rewrite: |_, _| Ok(()),
        },
    );
    let registry = register_responses_direct_hooks_with_key_catalog(&catalog);
    let request = registry
        .run_provider_request(
            &policy,
            &crate::projection_drop_log::V3ProjectionDropContext::disabled(),
            true,
            None,
        )
        .expect("registered request key catalog must be consumed by Direct");
    assert!(request.transport.body()["instructions"]
        .as_str()
        .unwrap()
        .contains("direct system hook"));
    assert_eq!(request.transport.body()["model"], "provider-wire-model");
    assert!(request.transport.body().get("metadata").is_none());
}

#[test]
fn direct_request_key_catalog_effect_reaches_responses_provider_wire_body() {
    let mut policy = direct_policy_with_models(
        "client-route-alias",
        "canonical-provider-model",
        "provider-wire-model",
    );
    policy.request_body = json!({
        "model":"client-route-alias",
        "instructions":"base system",
        "input":"hello",
        "tools":[{"type":"function","name":"lookup","description":"base tool","parameters":{"type":"object"}}]
    });
    let catalog = V3DirectRequestKeyHookCatalog::new(
        V3DirectRequestKeyMount {
            key: V3DirectRequestKeyKind::System,
            notify: request_key_notify,
            rewrite: direct_system_wire_mount,
        },
        V3DirectRequestKeyMount {
            key: V3DirectRequestKeyKind::Developer,
            notify: request_key_notify,
            rewrite: |_, _| Ok(()),
        },
        V3DirectRequestKeyMount {
            key: V3DirectRequestKeyKind::Tools,
            notify: request_key_notify,
            rewrite: direct_tools_wire_mount,
        },
    );
    let wire = responses_direct_request_projection_hook_with_key_catalog(&policy, &catalog)
        .expect("typed Direct request key catalog must project to provider wire");
    assert!(wire.body()["instructions"]
        .as_str()
        .unwrap()
        .contains("direct system hook"));
    assert!(wire.body()["tools"][0]["description"]
        .as_str()
        .unwrap()
        .contains("direct tools hook"));
    assert_eq!(wire.body()["model"], "provider-wire-model");
    assert!(wire.body().get("metadata").is_none());
}

#[test]
fn direct_responses_projection_preserves_current_image_for_selected_target() {
    let mut policy = direct_policy_with_models(
        "client-route-alias",
        "canonical-provider-model",
        "provider-wire-model",
    );
    policy
        .target
        .candidate
        .model_capabilities
        .push("multimodal".to_string());
    policy.request_body = json!({
        "model": "client-route-alias",
        "input": [{
            "type": "input_image",
            "image_url": "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg=="
        }]
    });
    let catalog = default_v3_direct_request_key_hook_catalog();
    let wire = responses_direct_request_projection_hook_with_key_catalog(&policy, &catalog)
        .expect("Direct request projection must use the selected target compat owner");
    assert_eq!(wire.body()["input"][0], policy.request_body["input"][0]);
}

#[test]
fn direct_request_key_catalog_effect_reaches_chat_provider_wire_body() {
    let base = direct_policy_with_models(
        "client-route-alias",
        "canonical-provider-model",
        "provider-wire-model",
    );
    let policy = V3ChatDirect11Policy {
        target: base.target,
        request_id: base.request_id,
        request_body: json!({
            "model":"client-route-alias",
            "messages":[
                {"role":"system","content":"base system"},
                {"role":"developer","content":"base developer"},
                {"role":"user","content":"hello"}
            ],
            "tools":[{"type":"function","function":{"name":"lookup","description":"base tool","parameters":{"type":"object"}}}]
        }),
    };
    let catalog = V3DirectRequestKeyHookCatalog::new(
        V3DirectRequestKeyMount {
            key: V3DirectRequestKeyKind::System,
            notify: request_key_notify,
            rewrite: direct_system_wire_mount,
        },
        V3DirectRequestKeyMount {
            key: V3DirectRequestKeyKind::Developer,
            notify: request_key_notify,
            rewrite: direct_developer_wire_mount,
        },
        V3DirectRequestKeyMount {
            key: V3DirectRequestKeyKind::Tools,
            notify: request_key_notify,
            rewrite: direct_tools_wire_mount,
        },
    );
    let wire = chat_direct_request_projection_hook_with_key_catalog(&policy, &catalog)
        .expect("typed Direct Chat request key catalog must project to provider wire");
    let messages = wire.body()["messages"].as_array().unwrap();
    assert!(messages.iter().any(|message| {
        message["role"] == "system"
            && message["content"]
                .as_str()
                .is_some_and(|content| content.contains("direct system hook"))
    }));
    assert!(messages.iter().any(|message| {
        message["role"] == "developer"
            && message["content"]
                .as_str()
                .is_some_and(|content| content.contains("direct developer hook"))
    }));
    assert!(wire.body()["tools"][0]["function"]["description"]
        .as_str()
        .unwrap()
        .contains("direct tools hook"));
    assert_eq!(wire.body()["model"], "provider-wire-model");
    assert!(wire.body().get("metadata").is_none());
}

#[test]
fn chat_direct_default_target_drops_unavailable_hosted_web_search_tool() {
    let base = direct_policy_with_models("gpt-5.5", "deepseek-v4.1-flash", "deepseek-v4.1-flash");
    let policy = V3ChatDirect11Policy {
        target: base.target,
        request_id: base.request_id,
        request_body: json!({
            "model": "gpt-5.5",
            "messages": [{"role": "user", "content": "summarize this"}],
            "tools": [
                {"type": "web_search_20250305", "name": "web_search"},
                {"type": "function", "function": {"name": "read_file", "parameters": {"type": "object"}}}
            ],
            "tool_choice": {"type": "web_search_20250305"}
        }),
    };
    let wire = chat_direct_request_projection_hook(&policy).expect("default provider wire");
    assert!(wire.body().get("web_search_options").is_none());
    assert!(wire.body().get("tool_choice").is_none());
    assert_eq!(wire.body()["tools"][0]["function"]["name"], "read_file");
    assert_eq!(wire.body()["tools"].as_array().map(Vec::len), Some(1));
}

#[test]
fn chat_direct_applies_declared_provider_compat_after_standard_projection() {
    let base = direct_policy_with_models(
        "client-route-alias",
        "canonical-provider-model",
        "provider-wire-model",
    );
    let mut target = base.target;
    target.candidate.compatibility_profile = Some("chat:openai".to_string());
    let policy = V3ChatDirect11Policy {
        target,
        request_id: base.request_id,
        request_body: json!({
            "model": "client-route-alias",
            "messages": [{"role": "user", "content": "hello"}],
            "prompt_cache_key": "session-1",
            "verbosity": "high"
        }),
    };
    let wire = chat_direct_request_projection_hook(&policy).expect("Direct Chat wire");
    assert!(wire.body().get("prompt_cache_key").is_none());
    assert!(wire.body().get("verbosity").is_none());
    assert_eq!(wire.body()["model"], "provider-wire-model");
    assert_eq!(wire.body()["messages"][0]["content"], "hello");
}

#[test]
fn chat_direct_codec_consumes_the_registered_key_catalog() {
    let base = direct_policy_with_models(
        "client-route-alias",
        "canonical-provider-model",
        "provider-wire-model",
    );
    let policy = V3ChatDirect11Policy {
        target: base.target,
        request_id: base.request_id,
        request_body: json!({
            "model":"client-route-alias",
            "messages":[{"role":"system","content":"base system"}],
            "tools":[]
        }),
    };
    let catalog = V3DirectRequestKeyHookCatalog::new(
        V3DirectRequestKeyMount {
            key: V3DirectRequestKeyKind::System,
            notify: request_key_notify,
            rewrite: direct_system_wire_mount,
        },
        V3DirectRequestKeyMount {
            key: V3DirectRequestKeyKind::Developer,
            notify: request_key_notify,
            rewrite: |_, _| Ok(()),
        },
        V3DirectRequestKeyMount {
            key: V3DirectRequestKeyKind::Tools,
            notify: request_key_notify,
            rewrite: |_, _| Ok(()),
        },
    );
    let request =
        <crate::kernel::V3ChatDirectCodec as crate::kernel::V3DirectProtocolCodec>::request_hooks()
            .run(
                policy.request_body.clone(),
                std::sync::Arc::new(policy),
                catalog,
                &crate::projection_drop_log::V3ProjectionDropContext::disabled(),
                true,
                None,
            )
            .expect("Chat codec must consume the adjacent typed key catalog");
    assert!(request.transport.body()["messages"][0]["content"]
        .as_str()
        .unwrap()
        .contains("direct system hook"));
    assert_eq!(request.transport.body()["model"], "provider-wire-model");
}

#[test]
fn responses_direct_openai_chat_target_uses_chat_transport_contract() {
    let registry = register_responses_direct_hooks();
    let mut policy = direct_policy_with_models(
        "client-route-alias",
        "deepseek-v4-flash",
        "deepseek-v4-flash",
    );
    policy.target.candidate.provider_type = "openai_chat".to_string();
    policy.request_body = json!({
        "model": "client-route-alias",
        "input": "hello",
        "reasoning": {"effort": "high"},
        "tools": [
            {"type": "function", "name": "exec_command"},
            {"type": "namespace", "name": "multi_agent_v1", "tools": [
                {"type": "function", "name": "spawn_agent", "parameters": {"type": "object"}}
            ]}
        ],
        "tool_choice": "required"
    });

    let request = registry
        .run_provider_request(
            &policy,
            &crate::projection_drop_log::V3ProjectionDropContext::disabled(),
            true,
            None,
        )
        .expect("direct OpenAI Chat target must build provider transport");
    assert!(request.transport.body().get("input").is_none());
    assert_eq!(request.transport.body()["messages"][0]["role"], "user");
    assert_eq!(request.transport.body()["messages"][0]["content"], "hello");
    assert!(
        request.transport.body().get("tool_choice").is_none(),
        "direct DeepSeek thinking wire must apply ProviderReqCompat06: {}",
        request.transport.body()
    );
    assert_eq!(request.transport.body()["tools"][1]["type"], "function");
    assert_eq!(
        request.transport.body()["tools"][1]["function"]["name"],
        "multi_agent_v1__spawn_agent"
    );
    assert!(request.transport.url().ends_with("/chat/completions"));
}

#[test]
fn direct_cipher_permission_reaches_non_gpt_transport_without_prestripping() {
    let registry = register_responses_direct_hooks();
    for model in ["minimax-m3", "deepseek-v4-flash"] {
        let mut policy = direct_policy_with_models(model, model, model);
        policy.request_body = json!({
            "model": model,
            "input":[{"type":"reasoning","id":"rs","encrypted_content":"private",
                      "summary":[{"type":"summary_text","text":"plain"}]},
                     {"role":"user","content":"hello"}]
        });
        let target =
            crate::provider_target::build_v3_direct_provider_target(&policy.target.candidate)
                .unwrap();
        let standalone = build_v3_provider_12_responses_wire_payload(
            "standalone",
            target,
            policy.request_body.clone(),
        )
        .unwrap();
        let public = &standalone.body()["input"][0];
        assert!(public.get("encrypted_content").is_none());
        if model == "deepseek-v4-flash" {
            assert_eq!(
                public["content"],
                json!([{"type":"reasoning_text","text":"plain"}])
            );
            assert!(public.get("summary").is_none());
        } else {
            assert_eq!(public["summary"][0]["text"], "plain");
        }
        let authorized = crate::hub_v1::is_v3_retain_request_cipher(Some(1), model).unwrap();
        assert!(!authorized);
        for permission in [authorized, !authorized] {
            let request = registry
                .run_provider_request(
                    &policy,
                    &V3ProjectionDropContext::disabled(),
                    permission,
                    None,
                )
                .unwrap();
            let mut expected = public.clone();
            if permission {
                expected["encrypted_content"] = json!("private");
            }
            assert_eq!(request.transport.body()["input"][0], expected, "{model}");
        }
    }
}

#[test]
fn responses_direct_responses_target_applies_deepseek_thinking_compat() {
    let registry = register_responses_direct_hooks();
    let mut policy = direct_policy_with_models(
        "client-route-alias",
        "deepseek-v4-flash",
        "deepseek-v4-flash",
    );
    policy.request_body = json!({
        "model": "client-route-alias",
        "input": "hello",
        "reasoning": {"effort": "high"},
        "tools": [{"type": "function", "name": "exec_command"}],
        "tool_choice": "required"
    });

    let request = registry
        .run_provider_request(
            &policy,
            &crate::projection_drop_log::V3ProjectionDropContext::disabled(),
            true,
            None,
        )
        .expect("direct Responses target must build provider transport");
    assert!(
        request.transport.body().get("tool_choice").is_none(),
        "direct Responses DeepSeek thinking wire must apply ProviderReqCompat06: {}",
        request.transport.body()
    );
}

#[test]
fn provider_model_binding_mismatch_is_internal_not_provider_failure() {
    let source = provider_error_source("V3Provider12ResponsesWirePayload")(
        V3ProviderError::ProviderModelBindingMismatch {
            request_id: "req-model-mismatch".to_string(),
            provider_id: "selected-provider".to_string(),
            expected_model: "provider-wire-model".to_string(),
            actual_model: Some("client-route-alias".to_string()),
        },
    )
    .expect("provider source must execute Error01 successfully");

    assert_eq!(source.source_kind, V3ErrorSourceKind::RuntimeFailure);
    assert_eq!(source.code, "provider_model_binding_mismatch");
    assert!(source.external_error.is_none());
    let internal = source.internal_error.expect("internal contract identity");
    assert_eq!(internal.internal_code, "500-150");
    assert_eq!(internal.node_id, "V3Provider12ResponsesWirePayload");
}

#[tokio::test]
async fn malformed_json_response_is_explicit_error() {
    let registry = register_responses_direct_hooks();
    let result = registry
        .run_response_projection_with_context(
            V3ProviderResp14Raw::from_json(
                "req",
                "test",
                200,
                vec![routecodex_v3_provider_responses::V3ProviderResponseHeader {
                    name: "content-type".to_string(),
                    value: b"application/json".to_vec(),
                }],
                b"not-json".to_vec(),
            ),
            V3DirectResponseCompatContext {
                provider_protocol: crate::hub_v1::V3HubProviderWireProtocol::Responses,
                canonical_model_id: "test-model".to_string(),
                model_capabilities: vec!["text".to_string()],
                compatibility_profile: None,
                tool_thinking_enabled: false,
                tool_thinking_turn_context: crate::hub_v1::V3ToolThinkingTurnContext::disabled(),
                custom_tool_function_binding: None,
                namespace_tool_identities: Default::default(),
                runtime_timing: crate::runtime_timing::V3RuntimeTimingState::start(),
            },
        )
        .await;
    let source = result
        .expect_err("malformed provider JSON must be an explicit error")
        .expect("Source-only response projection must not report an operator fault");
    assert_eq!(source.source_kind, V3ErrorSourceKind::ProviderFailure);
    assert!(source.internal_error.is_none());
    let external = source
        .external_error
        .expect("malformed provider JSON is external provider identity");
    assert_eq!(external.provider_id.as_deref(), Some("test"));
    assert_eq!(
        external.code.as_deref(),
        Some("PROVIDER_RESPONSE_JSON_INVALID")
    );
}

#[test]
fn provider_http_status_source_is_external_provider_identity_without_internal_code() {
    let source =
        provider_error_source("V3Transport13ResponsesHttpRequest")(V3ProviderError::HttpStatus {
            response: Box::new(V3ProviderHttpFailure {
                request_id: "req".to_string(),
                provider_id: "asxs-grok".to_string(),
                status: 429,
                headers: vec![V3ProviderResponseHeader {
                    name: "x-request-id".to_string(),
                    value: b"upstream-req".to_vec(),
                }],
                body: b"{\"error\":{\"code\":\"rate_limit\"}}".to_vec(),
                body_read_failure: None,
            }),
        })
        .expect("provider source must execute Error01 successfully");

    assert_eq!(source.source_kind, V3ErrorSourceKind::ProviderFailure);
    assert!(source.internal_error.is_none());
    let external = source.external_error.expect("external provider link");
    assert_eq!(external.status, Some(429));
    assert_eq!(external.provider_id.as_deref(), Some("asxs-grok"));
    assert_eq!(external.code.as_deref(), Some("HTTP_429"));
}

#[test]
fn provider_transport_source_is_external_transport_identity_without_internal_code() {
    let source =
        provider_error_source("V3Transport13ResponsesHttpRequest")(V3ProviderError::Transport {
            request_id: "req".to_string(),
            provider_id: "asxs-grok".to_string(),
            reason: "error sending request for url".to_string(),
        })
        .expect("provider source must execute Error01 successfully");

    assert_eq!(source.source_kind, V3ErrorSourceKind::ProviderFailure);
    assert!(source.internal_error.is_none());
    let external = source.external_error.expect("external transport link");
    assert_eq!(external.kind, V3ExternalErrorKind::Transport);
    assert_eq!(external.status, None);
    assert_eq!(external.provider_id.as_deref(), Some("asxs-grok"));
    assert_eq!(external.code.as_deref(), Some("TRANSPORT_ERROR"));
}

#[test]
fn provider_internal_transport_source_is_internal_runtime_identity() {
    let source = provider_error_source("V3Transport13ResponsesHttpRequest")(
        V3ProviderError::InternalTransport {
            request_id: "req".to_string(),
            provider_id: "asxs-grok".to_string(),
            lane: routecodex_v3_provider_responses::V3ProviderInternalTransportLane::Request,
            reason: "provider frame sequence mismatch".to_string(),
        },
    )
    .expect("provider source must execute Error01 successfully");

    assert_eq!(source.source_kind, V3ErrorSourceKind::RuntimeFailure);
    assert!(source.external_error.is_none());
    let internal = source.internal_error.expect("internal transport code");
    assert_eq!(internal.internal_code, "500-160");
    assert_eq!(internal.node_id, "V3Transport13ResponsesHttpRequest");
}

#[test]
fn provider_internal_transport_response_lane_projects_599() {
    let source = provider_error_source("V3ProviderResp14Raw")(V3ProviderError::InternalTransport {
        request_id: "req".to_string(),
        provider_id: "asxs-grok".to_string(),
        lane: routecodex_v3_provider_responses::V3ProviderInternalTransportLane::Response,
        reason: "provider frame sequence mismatch".to_string(),
    })
    .expect("provider source must execute Error01 successfully");

    assert_eq!(source.source_kind, V3ErrorSourceKind::RuntimeFailure);
    let internal = source
        .internal_error
        .as_ref()
        .expect("internal response lane code");
    assert_eq!(internal.internal_code, "500-200");
    assert_eq!(internal.node_id, "V3ProviderResp14Raw");
    let projected = routecodex_v3_error::V3ErrorHandlingCenter::handle(
        routecodex_v3_error::V3ErrorHandlingCenterInput {
            source,
            action_scope: routecodex_v3_error::V3ErrorActionScope::None,
            candidates_remaining: 0,
            source_status: None,
        },
    );
    assert_eq!(projected.status, 599);
}

#[test]
fn provider_local_auth_secret_failure_is_internal_runtime_identity() {
    let source = provider_error_source("V3Transport13ResponsesHttpRequest")(
        V3ProviderError::MissingAuthSecret {
            request_id: "req".to_string(),
            provider_id: "cc".to_string(),
            auth_alias: "key1".to_string(),
        },
    )
    .expect("provider source must execute Error01 successfully");

    assert_eq!(source.source_kind, V3ErrorSourceKind::RuntimeFailure);
    assert!(source.external_error.is_none());
    let internal = source.internal_error.expect("internal auth/runtime code");
    assert_eq!(internal.internal_code, "500-160");
    assert_eq!(internal.node_id, "V3Transport13ResponsesHttpRequest");
}

#[test]
fn malformed_current_image_source_is_client_input_without_internal_or_external_identity() {
    let source = provider_error_source("V3Provider12ResponsesWirePayload")(
        V3ProviderError::InvalidDataImage {
            request_id: "req".to_string(),
            media_type: "image/png".to_string(),
            reason: "base64 decode failed".to_string(),
        },
    )
    .expect("provider source must execute Error01 successfully");

    assert_eq!(source.source_kind, V3ErrorSourceKind::InvalidRequest);
    assert_eq!(source.code, "invalid_provider_request_payload");
    assert!(source.internal_error.is_none());
    assert!(source.external_error.is_none());
}

#[test]
fn invalid_request_provider_error_branch_preserves_client_input_identity() {
    let errors = [
        V3ProviderError::InvalidWireBody {
            request_id: "req-invalid-wire".to_string(),
        },
        V3ProviderError::InvalidStreamIntent {
            request_id: "req-invalid-stream".to_string(),
        },
        V3ProviderError::NamespaceToolFlattenFailed {
            request_id: "req-namespace".to_string(),
            detail: "namespace collision".to_string(),
        },
        V3ProviderError::FunctionToolShapeFailed {
            request_id: "req-function".to_string(),
            detail: "function shape".to_string(),
        },
    ];

    for error in errors {
        let source = provider_error_source_for_test("V3Provider12ResponsesWirePayload", error);
        assert_eq!(source.source_kind, V3ErrorSourceKind::InvalidRequest);
        assert_eq!(source.source_stage, "V3Provider12ResponsesWirePayload");
        assert_eq!(source.code, "invalid_provider_request_payload");
        assert!(source.internal_error.is_none());
        assert!(source.external_error.is_none());
    }
}

#[test]
fn local_provider_runtime_error_branch_preserves_internal_transport_identity() {
    let errors = [
        V3ProviderError::InvalidBaseUrl {
            request_id: "req-base-url".to_string(),
            provider_id: "provider-a".to_string(),
            reason: "invalid URL".to_string(),
        },
        V3ProviderError::AuthSecretRead {
            request_id: "req-auth-read".to_string(),
            provider_id: "provider-a".to_string(),
            auth_alias: "primary".to_string(),
            reason: "permission denied".to_string(),
        },
    ];

    for error in errors {
        let source = provider_error_source_for_test("V3Transport13ResponsesHttpRequest", error);
        assert_eq!(source.source_kind, V3ErrorSourceKind::RuntimeFailure);
        assert_eq!(source.source_stage, "V3Transport13ResponsesHttpRequest");
        assert_eq!(source.code, "provider_local_runtime_error");
        let internal = source
            .internal_error
            .expect("local runtime internal identity");
        assert_eq!(internal.internal_code, "500-160");
        assert_eq!(internal.node_id, "V3Transport13ResponsesHttpRequest");
        assert!(source.external_error.is_none());
    }
}

#[test]
fn oauth_credential_error_branch_preserves_internal_runtime_identity() {
    let source = provider_error_source_for_test(
        "V3Transport13ResponsesHttpRequest",
        V3ProviderError::OAuthCredential {
            request_id: "req-oauth".to_string(),
            provider_id: "provider-a".to_string(),
            auth_alias: "primary".to_string(),
            reason: routecodex_v3_oauth::V3OAuthError::RefreshRejected { status: 401 },
        },
    );

    assert_eq!(source.source_kind, V3ErrorSourceKind::RuntimeFailure);
    assert_eq!(source.source_stage, "V3Transport13ResponsesHttpRequest");
    assert_eq!(source.code, "provider_local_runtime_error");
    let internal = source
        .internal_error
        .expect("OAuth runtime failure internal identity");
    assert_eq!(internal.internal_code, "500-160");
    assert_eq!(internal.node_id, "V3Transport13ResponsesHttpRequest");
    assert!(source.external_error.is_none());
}

#[test]
fn concurrency_and_client_disconnect_branches_preserve_source_kind() {
    let concurrency = provider_error_source_for_test(
        "V3Target10ConcreteProviderSelected",
        V3ProviderError::ConcurrencyBusy {
            request_id: "req-concurrency".to_string(),
            provider_id: "provider-a".to_string(),
        },
    );
    assert_eq!(
        concurrency.source_kind,
        V3ErrorSourceKind::TargetPoolExhausted
    );
    assert_eq!(concurrency.code, "provider_concurrency_busy");
    assert!(concurrency.internal_error.is_none());
    assert!(concurrency.external_error.is_none());

    let disconnect = provider_error_source_for_test(
        "V3Transport13ResponsesHttpRequest",
        V3ProviderError::ClientDisconnect {
            request_id: "req-disconnect".to_string(),
            provider_id: "provider-a".to_string(),
        },
    );
    assert_eq!(disconnect.source_kind, V3ErrorSourceKind::ClientDisconnect);
    assert_eq!(disconnect.code, "client_disconnect");
    assert!(disconnect.internal_error.is_none());
    assert!(disconnect.external_error.is_none());
}

#[test]
fn external_provider_error_branch_preserves_external_identity() {
    let headers = vec![V3ProviderResponseHeader {
        name: "x-request-id".to_string(),
        value: b"upstream-request".to_vec(),
    }];
    let errors = [
        (
            V3ProviderError::Transport {
                request_id: "req-transport".to_string(),
                provider_id: "provider-transport".to_string(),
                reason: "connection reset".to_string(),
            },
            "provider_transport_error",
            "provider-transport",
            None,
        ),
        (
            V3ProviderError::WebSocketTransport {
                request_id: "req-ws-transport".to_string(),
                provider_id: "provider-ws".to_string(),
                reason: "socket closed".to_string(),
            },
            "provider_transport_error",
            "provider-ws",
            None,
        ),
        (
            V3ProviderError::WebSocketProtocol {
                request_id: "req-ws-protocol".to_string(),
                provider_id: "provider-ws".to_string(),
                reason: "invalid event".to_string(),
            },
            "provider_websocket_protocol_error",
            "provider-ws",
            None,
        ),
        (
            V3ProviderError::WebSocketProviderEvent {
                request_id: "req-ws-event".to_string(),
                provider_id: "provider-ws".to_string(),
                status: Some(429),
                code: Some("rate_limit".to_string()),
                message: "slow down".to_string(),
            },
            "rate_limit",
            "provider-ws",
            Some(429),
        ),
        (
            V3ProviderError::UnexpectedContentType {
                request_id: "req-content-type".to_string(),
                provider_id: "provider-content".to_string(),
                expected: "application/json",
                content_type: Some("text/plain".to_string()),
                status: 200,
                headers: headers.clone(),
            },
            "provider_content_type_unexpected",
            "provider-content",
            None,
        ),
        (
            V3ProviderError::ResponseBodyUnreadable {
                request_id: "req-body-read".to_string(),
                provider_id: "provider-body".to_string(),
                status: 503,
                headers: headers.clone(),
                reason: "body stream failed".to_string(),
                origin: routecodex_v3_provider_responses::V3ProviderBodyReadFailureOrigin::UpstreamReadError,
            },
            "provider_transport_error",
            "provider-body",
            None,
        ),
        (
            V3ProviderError::ResponseBody {
                request_id: "req-body".to_string(),
                provider_id: "provider-body".to_string(),
                reason: "invalid JSON".to_string(),
            },
            "provider_response_body_error",
            "provider-body",
            None,
        ),
        (
            V3ProviderError::MalformedSse {
                request_id: "req-sse".to_string(),
                provider_id: "provider-sse".to_string(),
                reason: "missing terminal".to_string(),
            },
            "provider_malformed_sse",
            "provider-sse",
            None,
        ),
    ];

    for (error, expected_code, expected_provider_id, expected_status) in errors {
        let source = provider_error_source_for_test("V3ProviderResp14Raw", error);
        assert_eq!(source.source_kind, V3ErrorSourceKind::ProviderFailure);
        assert_eq!(source.source_stage, "V3ProviderResp14Raw");
        assert_eq!(source.code, expected_code);
        assert!(source.internal_error.is_none());
        let external = source.external_error.expect("external provider identity");
        assert_eq!(external.provider_id.as_deref(), Some(expected_provider_id));
        assert_eq!(external.status, expected_status);
    }
}
