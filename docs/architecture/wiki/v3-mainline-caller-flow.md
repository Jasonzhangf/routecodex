<!-- AUTO-GENERATED: do not edit by hand. Rebuild with `npm run render:v3-mainline-caller-flow`. -->

# V3 Mainline Caller Flow

Source: `docs/architecture/v3-mainline-call-map.yml`

Generated view: 96 functional paths, 582 caller edges.

This page renders the V3 mainline edge truth as top-down caller graphs. Each functional path is grouped by implementation module and each edge shows both the function call and the contract-node transition.

Review rule: a provider/runtime response must not jump directly to client/server projection. It must pass through the response chain (`ProviderRespCompat02ProviderCompat -> V3HubRespInbound02Normalized -> V3HubRespChatProcess03Governed -> V3HubRespOutbound05ClientSemantic -> V3ServerRespOutbound06ClientFrame`) unless it is an explicitly separate direct lifecycle with its own declared nodes.

## Module caller overview

```mermaid
flowchart TD
  module_docs["docs"]
  module_docs__manifest["docs::manifest"]
  module_provider_compat_core["provider-compat-core"]
  module_routecodex_v3_admin["routecodex-v3-admin"]
  module_routecodex_v3_agent_memory["routecodex-v3-agent-memory"]
  module_routecodex_v3_hooks["routecodex-v3-hooks"]
  module_routecodex_v3_oauth["routecodex-v3-oauth"]
  module_routecodex_v3_protocols["routecodex-v3-protocols"]
  module_routecodex_v3_route_classifier["routecodex-v3-route-classifier"]
  module_routecodex_v3_sse["routecodex-v3-sse"]
  module_v3_cli["v3-cli"]
  module_v3_config["v3-config"]
  module_v3_debug["v3-debug"]
  module_v3_error["v3-error"]
  module_v3_lifecycle["v3-lifecycle"]
  module_v3_provider_responses["v3-provider-responses"]
  module_v3_runtime["v3-runtime"]
  module_v3_runtime__hub_v1["v3-runtime::hub_v1"]
  module_v3_server["v3-server"]
  module_v3_target["v3-target"]
  module_v3_virtual_router["v3-virtual-router"]
  module_v3_admin_webui["v3/admin-webui"]
  module_v3_scripts["v3/scripts"]
  module_v3_vendor["v3/vendor"]
  module_routecodex_v3_admin -->|22 edges / 9 paths| module_routecodex_v3_admin
  module_routecodex_v3_admin -->|1 edges / 1 paths| module_v3_config
  module_routecodex_v3_admin -->|2 edges / 2 paths| module_v3_debug
  module_routecodex_v3_admin -->|2 edges / 1 paths| module_v3_server
  module_routecodex_v3_hooks -->|5 edges / 1 paths| module_routecodex_v3_hooks
  module_routecodex_v3_oauth -->|3 edges / 1 paths| module_routecodex_v3_oauth
  module_routecodex_v3_protocols -->|2 edges / 2 paths| module_routecodex_v3_protocols
  module_routecodex_v3_route_classifier -->|2 edges / 1 paths| module_routecodex_v3_route_classifier
  module_routecodex_v3_sse -->|2 edges / 1 paths| module_routecodex_v3_sse
  module_v3_cli -->|1 edges / 1 paths| module_v3_lifecycle
  module_v3_config -->|1 edges / 1 paths| module_docs__manifest
  module_v3_config -->|17 edges / 8 paths| module_v3_config
  module_v3_debug -->|7 edges / 3 paths| module_v3_debug
  module_v3_lifecycle -->|1 edges / 1 paths| module_routecodex_v3_hooks
  module_v3_lifecycle -->|1 edges / 1 paths| module_v3_config
  module_v3_lifecycle -->|35 edges / 5 paths| module_v3_lifecycle
  module_v3_lifecycle -->|1 edges / 1 paths| module_v3_runtime
  module_v3_lifecycle -->|9 edges / 4 paths| module_v3_server
  module_v3_provider_responses -->|1 edges / 1 paths| module_provider_compat_core
  module_v3_provider_responses -->|1 edges / 1 paths| module_routecodex_v3_oauth
  module_v3_provider_responses -->|1 edges / 1 paths| module_routecodex_v3_sse
  module_v3_provider_responses -->|9 edges / 7 paths| module_v3_provider_responses
  module_v3_provider_responses -->|1 edges / 1 paths| module_v3_runtime
  module_v3_runtime__hub_v1 -->|7 edges / 6 paths| module_provider_compat_core
  module_v3_runtime__hub_v1 -->|2 edges / 1 paths| module_routecodex_v3_agent_memory
  module_v3_runtime__hub_v1 -->|7 edges / 4 paths| module_routecodex_v3_protocols
  module_v3_runtime__hub_v1 -->|1 edges / 1 paths| module_routecodex_v3_sse
  module_v3_runtime__hub_v1 -->|2 edges / 2 paths| module_v3_error
  module_v3_runtime__hub_v1 -->|5 edges / 5 paths| module_v3_provider_responses
  module_v3_runtime__hub_v1 -->|22 edges / 9 paths| module_v3_runtime
  module_v3_runtime__hub_v1 -->|141 edges / 31 paths| module_v3_runtime__hub_v1
  module_v3_runtime -->|1 edges / 1 paths| module_provider_compat_core
  module_v3_runtime -->|2 edges / 1 paths| module_routecodex_v3_agent_memory
  module_v3_runtime -->|4 edges / 3 paths| module_routecodex_v3_route_classifier
  module_v3_runtime -->|1 edges / 1 paths| module_routecodex_v3_sse
  module_v3_runtime -->|5 edges / 1 paths| module_v3_debug
  module_v3_runtime -->|8 edges / 5 paths| module_v3_error
  module_v3_runtime -->|21 edges / 7 paths| module_v3_provider_responses
  module_v3_runtime -->|66 edges / 22 paths| module_v3_runtime
  module_v3_runtime -->|45 edges / 14 paths| module_v3_runtime__hub_v1
  module_v3_runtime -->|3 edges / 1 paths| module_v3_target
  module_v3_runtime -->|6 edges / 2 paths| module_v3_virtual_router
  module_v3_server -->|1 edges / 1 paths| module_routecodex_v3_sse
  module_v3_server -->|4 edges / 3 paths| module_v3_config
  module_v3_server -->|11 edges / 6 paths| module_v3_debug
  module_v3_server -->|2 edges / 2 paths| module_v3_error
  module_v3_server -->|8 edges / 6 paths| module_v3_runtime
  module_v3_server -->|7 edges / 5 paths| module_v3_runtime__hub_v1
  module_v3_server -->|57 edges / 22 paths| module_v3_server
  module_v3_server -->|1 edges / 1 paths| module_v3_vendor
  module_v3_target -->|1 edges / 1 paths| module_v3_provider_responses
  module_v3_target -->|2 edges / 2 paths| module_v3_target
  module_v3_admin_webui -->|2 edges / 2 paths| module_v3_admin_webui
  module_v3_scripts -->|2 edges / 1 paths| module_docs
  module_v3_scripts -->|1 edges / 1 paths| module_docs__manifest
  module_v3_scripts -->|6 edges / 3 paths| module_v3_scripts
  module_v3_vendor -->|1 edges / 1 paths| module_v3_vendor
```

| From module | To module | Edges | Functional paths |
| --- | --- | ---: | --- |
| routecodex-v3-admin | routecodex-v3-admin | 22 | `v3.active_key_selection_control`<br/>`v3.admin.control_plane_admission`<br/>`v3.admin.environment_projection`<br/>`v3.admin.observability_status_projection`<br/>`v3.admin.provider_authoring_write`<br/>`v3.admin.provider_candidate_probe`<br/>`v3.admin.provider_patrol_plan_authoring`<br/>`v3.admin.provider_patrol_run`<br/>`v3.admin.provider_usage_query` |
| routecodex-v3-admin | v3-config | 1 | `v3.active_key_selection_control` |
| routecodex-v3-admin | v3-debug | 2 | `v3.admin.provider_usage_query`<br/>`v3.server.internal_observability_projection` |
| routecodex-v3-admin | v3-server | 2 | `v3.active_key_selection_control` |
| routecodex-v3-hooks | routecodex-v3-hooks | 5 | `v3.rcc_internal_hooks_sidecar` |
| routecodex-v3-oauth | routecodex-v3-oauth | 3 | `v3.provider_oauth_credentials.mainline` |
| routecodex-v3-protocols | routecodex-v3-protocols | 2 | `v3.provider_tool_markup.direct_parser_binding`<br/>`v3.responses_chat_sse_typed_tree` |
| routecodex-v3-route-classifier | routecodex-v3-route-classifier | 2 | `v3.route_policy.condition_evaluation` |
| routecodex-v3-sse | routecodex-v3-sse | 2 | `v3.sse.transport_boundary` |
| v3-cli | v3-lifecycle | 1 | `v3.server.managed_lifecycle` |
| v3-config | docs::manifest | 1 | `v3.entry_protocol_endpoint_binding.mainline` |
| v3-config | v3-config | 17 | `v3.config.compact_hub_v1_defaults`<br/>`v3.config.compile`<br/>`v3.config.provider_sse_timeout_projection.mainline`<br/>`v3.config.server_manifest_compile.mainline`<br/>`v3.entry_protocol_endpoint_binding.mainline`<br/>`v3.entry_protocol_registry_contract.mainline`<br/>`v3.provider_oauth_credentials.mainline`<br/>`v3.user_config.compile` |
| v3-debug | v3-debug | 7 | `v3.codex_sample_retention_snap_scope`<br/>`v3.error.raw_wire_evidence`<br/>`v3.managed_restart_attempt` |
| v3-lifecycle | routecodex-v3-hooks | 1 | `v3.rcc_internal_hooks_sidecar` |
| v3-lifecycle | v3-config | 1 | `v3.user_config.compile` |
| v3-lifecycle | v3-lifecycle | 35 | `v3.active_key_control_exec_handoff`<br/>`v3.managed_restart_attempt`<br/>`v3.rcc_internal_hooks_sidecar`<br/>`v3.runtime_fd_limit`<br/>`v3.server.managed_lifecycle` |
| v3-lifecycle | v3-runtime | 1 | `v3.managed_restart_attempt` |
| v3-lifecycle | v3-server | 9 | `v3.active_key_control_exec_handoff`<br/>`v3.active_key_selection_control`<br/>`v3.managed_restart_attempt`<br/>`v3.server.managed_lifecycle` |
| v3-provider-responses | provider-compat-core | 1 | `v3.provider_compat.zen_health_probe` |
| v3-provider-responses | routecodex-v3-oauth | 1 | `v3.provider_oauth_credentials.mainline` |
| v3-provider-responses | routecodex-v3-sse | 1 | `v3.sse.transport_boundary` |
| v3-provider-responses | v3-provider-responses | 9 | `v3.config.provider_sse_timeout_projection.mainline`<br/>`v3.debug_error_foundation.mainline`<br/>`v3.execution_control_payload_architecture`<br/>`v3.provider_global_cooldown_persistence`<br/>`v3.provider_oauth_credentials.mainline`<br/>`v3.responses.websocket_v2.transport_hardening`<br/>`v3.responses_direct.required_mainline` |
| v3-provider-responses | v3-runtime | 1 | `v3.provider_oauth_credentials.mainline` |
| v3-runtime::hub_v1 | provider-compat-core | 7 | `v3.opencode_zen_tcm.request`<br/>`v3.opencode_zen_tcm.response`<br/>`v3.protocol_conversion_field_parity`<br/>`v3.provider_compat_profile.request`<br/>`v3.provider_compat_profile.response`<br/>`v3.selected_provider_model_binding` |
| v3-runtime::hub_v1 | routecodex-v3-agent-memory | 2 | `v3.memory_raw_capture` |
| v3-runtime::hub_v1 | routecodex-v3-protocols | 7 | `v3.openai_chat_sse_typed_tree`<br/>`v3.provider_action_gate.mainline`<br/>`v3.provider_tool_markup.relay_parser_bindings`<br/>`v3.responses_chat_sse_typed_tree` |
| v3-runtime::hub_v1 | routecodex-v3-sse | 1 | `v3.sse.protocol_codec_projection_boundary` |
| v3-runtime::hub_v1 | v3-error | 2 | `v3.provider_global_subscription_probe`<br/>`v3.route_policy.condition_evaluation` |
| v3-runtime::hub_v1 | v3-provider-responses | 5 | `v3.anthropic_relay.controlled_runtime`<br/>`v3.gemini_relay.controlled_runtime`<br/>`v3.hub_relay.runtime_closeout`<br/>`v3.openai_chat_relay.controlled_runtime`<br/>`v3.responses_relay.source_server_entry` |
| v3-runtime::hub_v1 | v3-runtime | 22 | `v3.openai_chat_relay.controlled_runtime`<br/>`v3.operation_runner.dagpipe.request`<br/>`v3.operation_runner.dagpipe.response`<br/>`v3.provider_action_gate.mainline`<br/>`v3.provider_declared_successor_selection`<br/>`v3.provider_global_subscription_probe`<br/>`v3.provider_tool_markup.relay_parser_bindings`<br/>`v3.runtime_timing_observability.mainline`<br/>`v3.selected_provider_model_binding` |
| v3-runtime::hub_v1 | v3-runtime::hub_v1 | 141 | `v3.anthropic_relay.controlled_runtime`<br/>`v3.config.provider_sse_timeout_projection.mainline`<br/>`v3.console_human_readable_layering.mainline`<br/>`v3.debug_error_foundation.mainline`<br/>`v3.execution_control_payload_architecture`<br/>`v3.gemini_relay.controlled_runtime`<br/>`v3.hub_pipeline.v1.relay_request_source_slice`<br/>`v3.hub_pipeline.v1.relay_response_source_slice`<br/>`v3.hub_pipeline.v1.request`<br/>`v3.hub_pipeline.v1.response`<br/>`v3.hub_relay.runtime_closeout`<br/>`v3.openai_chat_relay.controlled_runtime`<br/>`v3.openai_chat_sse_typed_tree`<br/>`v3.operation_runner.dagpipe.request`<br/>`v3.operation_runner.dagpipe.response`<br/>`v3.protocol_conversion.gemini_standard_bridge`<br/>`v3.protocol_conversion_field_parity`<br/>`v3.protocol_conversion_field_parity.outbound_helper_bindings`<br/>`v3.protocol_normalization_tool_governance_boundary`<br/>`v3.provider_action_gate.mainline`<br/>`v3.provider_compat.request_invalid_error_source`<br/>`v3.provider_response_error_policy_closeout`<br/>`v3.provider_tool_markup.relay_parser_bindings`<br/>`v3.resp03_tool_governance_gap_closeout`<br/>`v3.responses_chat_sse_typed_tree`<br/>`v3.responses_direct_full_attempt_commit`<br/>`v3.responses_provider_event.gemini_materialization`<br/>`v3.responses_provider_event.terminal_merge`<br/>`v3.runtime_timing_observability.mainline`<br/>`v3.sse.protocol_codec_projection_boundary`<br/>`v3.tool_thinking_hook_skeleton.mainline` |
| v3-runtime | provider-compat-core | 1 | `v3.sse_error_and_direct_consumer_pre_wiring` |
| v3-runtime | routecodex-v3-agent-memory | 2 | `v3.memory_raw_capture` |
| v3-runtime | routecodex-v3-route-classifier | 4 | `v3.route_classifier.facts_classification`<br/>`v3.route_policy.condition_evaluation`<br/>`vr.current_turn_typed_route_facts` |
| v3-runtime | routecodex-v3-sse | 1 | `v3.sse_error_and_direct_consumer_pre_wiring` |
| v3-runtime | v3-debug | 5 | `v3.debug_error_foundation.mainline` |
| v3-runtime | v3-error | 8 | `v3.debug_error_foundation.mainline`<br/>`v3.execution_control_payload_architecture`<br/>`v3.hub_relay.response_failure_entry`<br/>`v3.provider_key_health_model_granularity`<br/>`v3.route_policy.condition_evaluation` |
| v3-runtime | v3-provider-responses | 21 | `v3.debug_error_foundation.mainline`<br/>`v3.provider_global_cooldown_persistence`<br/>`v3.provider_global_subscription_probe`<br/>`v3.provider_key_health_model_granularity`<br/>`v3.responses_direct.required_mainline`<br/>`v3.route_policy.condition_evaluation`<br/>`v3.selected_provider_model_binding` |
| v3-runtime | v3-runtime | 66 | `v3.console_human_readable_layering.mainline`<br/>`v3.debug_error_foundation.mainline`<br/>`v3.direct.request_key_hooks`<br/>`v3.direct_sse_accept_skeleton`<br/>`v3.execution_control_payload_architecture`<br/>`v3.memory_raw_capture`<br/>`v3.openai_chat_relay.controlled_runtime`<br/>`v3.operation_runner.dagpipe.error`<br/>`v3.operation_runner.dagpipe.request`<br/>`v3.operation_runner.dagpipe.response`<br/>`v3.provider_action_gate.mainline`<br/>`v3.provider_declared_successor_selection`<br/>`v3.provider_global_subscription_probe`<br/>`v3.provider_response_error_policy_closeout`<br/>`v3.responses_direct.required_mainline`<br/>`v3.responses_direct_full_attempt_commit`<br/>`v3.route_policy.condition_evaluation`<br/>`v3.runtime_timing_observability.mainline`<br/>`v3.selected_provider_model_binding`<br/>`v3.sse_error_and_direct_consumer_pre_wiring`<br/>`v3.target.session_global_selection`<br/>`v3.tool_thinking_hook_skeleton.mainline` |
| v3-runtime | v3-runtime::hub_v1 | 45 | `v3.console_human_readable_layering.mainline`<br/>`v3.error.raw_wire_evidence`<br/>`v3.hub_pipeline.v1.hook_registry_compile`<br/>`v3.hub_pipeline.v1.relay_payload_copy_runtime_probes`<br/>`v3.operation_runner.dagpipe.request`<br/>`v3.protocol.anthropic.characterization`<br/>`v3.protocol.gemini.characterization`<br/>`v3.protocol.openai_chat.characterization`<br/>`v3.protocol_conversion_field_parity`<br/>`v3.protocol_normalization_tool_governance_boundary`<br/>`v3.provider_action_gate.mainline`<br/>`v3.provider_response_error_policy_closeout`<br/>`v3.runtime_timing_observability.mainline`<br/>`v3.tool_thinking_hook_skeleton.mainline` |
| v3-runtime | v3-target | 3 | `v3.responses_direct.required_mainline` |
| v3-runtime | v3-virtual-router | 6 | `v3.responses_direct.required_mainline`<br/>`v3.route_policy.condition_evaluation` |
| v3-server | routecodex-v3-sse | 1 | `v3.sse.http_keepalive_boundary` |
| v3-server | v3-config | 4 | `v3.active_key_selection_control`<br/>`v3.entry_protocol_endpoint_binding.mainline`<br/>`v3.models.capability_catalog` |
| v3-server | v3-debug | 11 | `v3.codex_sample_retention_snap_scope`<br/>`v3.debug_error_foundation.mainline`<br/>`v3.execution_control_payload_architecture`<br/>`v3.managed_restart_attempt`<br/>`v3.server.internal_observability_projection`<br/>`v3.server.startup` |
| v3-server | v3-error | 2 | `v3.debug_error_foundation.mainline`<br/>`v3.server.startup` |
| v3-server | v3-runtime | 8 | `v3.provider_global_cooldown_persistence`<br/>`v3.provider_global_subscription_probe`<br/>`v3.responses.inbound_websocket_proxy`<br/>`v3.responses_direct.required_mainline`<br/>`v3.server.startup`<br/>`v3.target.session_global_selection` |
| v3-server | v3-runtime::hub_v1 | 7 | `v3.anthropic_relay.controlled_runtime`<br/>`v3.gemini_relay.controlled_runtime`<br/>`v3.openai_chat_relay.controlled_runtime`<br/>`v3.responses_relay.source_server_entry`<br/>`v3.runtime_timing_observability.mainline` |
| v3-server | v3-server | 57 | `v3.active_key_control_exec_handoff`<br/>`v3.active_key_selection_control`<br/>`v3.client_sse_head_commit`<br/>`v3.console_human_readable_layering.mainline`<br/>`v3.console_request_count_visibility.mainline`<br/>`v3.direct_sse_accept_skeleton`<br/>`v3.entry_protocol_endpoint_binding.mainline`<br/>`v3.error.raw_wire_evidence`<br/>`v3.execution_control_payload_architecture`<br/>`v3.gemini_relay.controlled_runtime`<br/>`v3.managed_restart_attempt`<br/>`v3.models.capability_catalog`<br/>`v3.openai_chat_relay.controlled_runtime`<br/>`v3.provider_global_subscription_probe`<br/>`v3.responses.inbound_websocket_proxy`<br/>`v3.responses_direct.required_mainline`<br/>`v3.responses_relay.source_server_entry`<br/>`v3.responses_session_admission`<br/>`v3.runtime_restart_handoff_skeleton`<br/>`v3.runtime_timing_observability.mainline`<br/>`v3.server.startup`<br/>`v3.sse.transport_boundary` |
| v3-server | v3/vendor | 1 | `v3.server.startup` |
| v3-target | v3-provider-responses | 1 | `v3.provider_key_health_model_granularity` |
| v3-target | v3-target | 2 | `v3.provider_oauth_credentials.mainline`<br/>`v3.target.session_global_selection` |
| v3/admin-webui | v3/admin-webui | 2 | `v3.admin.observability_status_projection`<br/>`v3.admin.provider_usage_query` |
| v3/scripts | docs | 2 | `v3.live_provider_compat.parity` |
| v3/scripts | docs::manifest | 1 | `v3.live_provider_compat.parity` |
| v3/scripts | v3/scripts | 6 | `v3.build_test_artifact_budget`<br/>`v3.direct.request_key_hooks`<br/>`v3.global_binary_install` |
| v3/vendor | v3/vendor | 1 | `v3.server.startup` |

## Auto audit /补救清单

### Forbidden direct response projection edges

- none

### Forbidden source registered direct response edges

- none

### Binding-pending edges

- none

### Missing caller/callee fields

- none

## Functional caller paths

## v3.active_key_selection_control

Server-owned local endpoint discovery connects Admin selection controls to the selected listener; Target remains the sole queue-state owner.

Owner feature: `v3.virtual_router_target_interpreter`

```mermaid
flowchart TD
  subgraph c_0_v3_active_key_selection_control_m_routecodex_v3_admin["routecodex-v3-admin"]
    c_0_v3_active_key_selection_control_0["routecodex-v3-admin<br/>release_active_key<br/><small>routecodex-v3-admin/src/api/routes.rs</small>"]
    c_0_v3_active_key_selection_control_1["routecodex-v3-admin<br/>forward_selection_control<br/><small>routecodex-v3-admin/src/api/routes.rs</small>"]
    c_0_v3_active_key_selection_control_2["routecodex-v3-admin<br/>send_selection_control<br/><small>routecodex-v3-admin/src/api/routes.rs</small>"]
    c_0_v3_active_key_selection_control_3["routecodex-v3-admin<br/>aggregate_active_keys<br/><small>routecodex-v3-admin/src/api/routes.rs</small>"]
  end
  subgraph c_0_v3_active_key_selection_control_m_v3_config["v3-config"]
    c_0_v3_active_key_selection_control_10["v3-config<br/>V3ActiveKeyControlPaths::with_write_until<br/><small>routecodex-v3-config/src/active_key_control_storage.rs</small>"]
    c_0_v3_active_key_selection_control_11["v3-config<br/>V3ActiveKeyControlPaths::read_until<br/><small>routecodex-v3-config/src/active_key_control_storage.rs</small>"]
  end
  subgraph c_0_v3_active_key_selection_control_m_v3_lifecycle["v3-lifecycle"]
    c_0_v3_active_key_selection_control_13["v3-lifecycle<br/>run_managed_control_loop<br/><small>routecodex-v3-lifecycle/src/control_plane.rs</small>"]
  end
  subgraph c_0_v3_active_key_selection_control_m_v3_server["v3-server"]
    c_0_v3_active_key_selection_control_4["v3-server<br/>active_keys_status<br/><small>routecodex-v3-server/src/lib.rs</small>"]
    c_0_v3_active_key_selection_control_5["v3-server<br/>active_keys_release<br/><small>routecodex-v3-server/src/lib.rs</small>"]
    c_0_v3_active_key_selection_control_6["v3-server<br/>start_active_key_control_companion<br/><small>routecodex-v3-server/src/lib.rs</small>"]
    c_0_v3_active_key_selection_control_7["v3-server<br/>publish_startup_record<br/><small>routecodex-v3-server/src/active_key_control.rs</small>"]
    c_0_v3_active_key_selection_control_8["v3-server<br/>ActiveKeyControlOwner::close_until<br/><small>routecodex-v3-server/src/lib.rs</small>"]
    c_0_v3_active_key_selection_control_9["v3-server<br/>remove_owned_record_until<br/><small>routecodex-v3-server/src/active_key_control.rs</small>"]
    c_0_v3_active_key_selection_control_12["v3-server<br/>V3ServerAggregateHandle::shutdown_listener_ports<br/><small>routecodex-v3-server/src/lib.rs</small>"]
    c_0_v3_active_key_selection_control_14["v3-server<br/>ActiveKeyControlOwner::drop<br/><small>routecodex-v3-server/src/lib.rs</small>"]
    c_0_v3_active_key_selection_control_15["v3-server<br/>try_remove_owned_record<br/><small>routecodex-v3-server/src/active_key_control.rs</small>"]
  end
  c_0_v3_active_key_selection_control_0 -->|v3-active-control-release-dispatch<br/>V3AdminSelectionControlRequested → V3AdminSelectionControlForwarded| c_0_v3_active_key_selection_control_1
  c_0_v3_active_key_selection_control_1 -->|v3-active-control-scoped-forward<br/>V3AdminSelectionControlRequested → V3AdminSelectionControlForwarded| c_0_v3_active_key_selection_control_2
  c_0_v3_active_key_selection_control_3 -->|v3-active-control-aggregate-fanout<br/>V3AdminSelectionControlRequested → V3AdminSelectionControlForwarded| c_0_v3_active_key_selection_control_2
  c_0_v3_active_key_selection_control_2 -->|v3-active-control-status-http<br/>V3AdminSelectionControlForwarded → V3ServerActiveKeysStatus| c_0_v3_active_key_selection_control_4
  c_0_v3_active_key_selection_control_2 -->|v3-active-control-release-http<br/>V3AdminSelectionControlForwarded → V3ServerActiveKeysRelease| c_0_v3_active_key_selection_control_5
  c_0_v3_active_key_selection_control_6 -->|v3-active-control-companion-publish<br/>V3ServerActiveKeyControlBound → V3ServerActiveKeyControlPublished| c_0_v3_active_key_selection_control_7
  c_0_v3_active_key_selection_control_8 -->|v3-active-control-owner-close<br/>V3ServerActiveKeyControlPublished → V3ServerActiveKeyControlClosed| c_0_v3_active_key_selection_control_9
  c_0_v3_active_key_selection_control_7 -->|v3-active-control-storage-publish<br/>V3ServerActiveKeyControlBound → V3ServerActiveKeyControlPublished| c_0_v3_active_key_selection_control_10
  c_0_v3_active_key_selection_control_9 -->|v3-active-control-storage-remove<br/>V3ServerActiveKeyControlPublished → V3ServerActiveKeyControlClosed| c_0_v3_active_key_selection_control_10
  c_0_v3_active_key_selection_control_2 -->|v3-active-control-storage-read<br/>V3ServerActiveKeyControlPublished → V3AdminSelectionControlForwarded| c_0_v3_active_key_selection_control_11
  c_0_v3_active_key_selection_control_12 -->|v3-active-control-partial-release<br/>V3ServerActiveKeyControlPublished → V3ServerActiveKeyControlClosed| c_0_v3_active_key_selection_control_8
  c_0_v3_active_key_selection_control_13 -->|v3-active-control-managed-release<br/>V3ServerActiveKeyControlPublished → V3ServerActiveKeyControlClosed| c_0_v3_active_key_selection_control_12
  c_0_v3_active_key_selection_control_14 -->|v3-active-control-drop-try<br/>V3ServerActiveKeyControlPublished → V3ServerActiveKeyControlClosed| c_0_v3_active_key_selection_control_15
```

| Step | Node edge | Status | Caller | Callee | Owner |
| --- | --- | --- | --- | --- | --- |
| `v3-active-control-release-dispatch` | `V3AdminSelectionControlRequested` → `V3AdminSelectionControlForwarded` | anchored | release_active_key<br/><small>routecodex-v3-admin/src/api/routes.rs</small> | forward_selection_control<br/><small>routecodex-v3-admin/src/api/routes.rs</small> | `v3.admin_observability_aggregation` |
| `v3-active-control-scoped-forward` | `V3AdminSelectionControlRequested` → `V3AdminSelectionControlForwarded` | anchored | forward_selection_control<br/><small>routecodex-v3-admin/src/api/routes.rs</small> | send_selection_control<br/><small>routecodex-v3-admin/src/api/routes.rs</small> | `v3.admin_observability_aggregation` |
| `v3-active-control-aggregate-fanout` | `V3AdminSelectionControlRequested` → `V3AdminSelectionControlForwarded` | anchored | aggregate_active_keys<br/><small>routecodex-v3-admin/src/api/routes.rs</small> | send_selection_control<br/><small>routecodex-v3-admin/src/api/routes.rs</small> | `v3.admin_observability_aggregation` |
| `v3-active-control-status-http` | `V3AdminSelectionControlForwarded` → `V3ServerActiveKeysStatus` | anchored | send_selection_control<br/><small>routecodex-v3-admin/src/api/routes.rs</small> | active_keys_status<br/><small>routecodex-v3-server/src/lib.rs</small> | `v3.admin_observability_aggregation` |
| `v3-active-control-release-http` | `V3AdminSelectionControlForwarded` → `V3ServerActiveKeysRelease` | anchored | send_selection_control<br/><small>routecodex-v3-admin/src/api/routes.rs</small> | active_keys_release<br/><small>routecodex-v3-server/src/lib.rs</small> | `v3.admin_observability_aggregation` |
| `v3-active-control-companion-publish` | `V3ServerActiveKeyControlBound` → `V3ServerActiveKeyControlPublished` | anchored | start_active_key_control_companion<br/><small>routecodex-v3-server/src/lib.rs</small> | publish_startup_record<br/><small>routecodex-v3-server/src/active_key_control.rs</small> | `v3.config_server_full_function` |
| `v3-active-control-owner-close` | `V3ServerActiveKeyControlPublished` → `V3ServerActiveKeyControlClosed` | anchored | ActiveKeyControlOwner::close_until<br/><small>routecodex-v3-server/src/lib.rs</small> | remove_owned_record_until<br/><small>routecodex-v3-server/src/active_key_control.rs</small> | `v3.config_server_full_function` |
| `v3-active-control-storage-publish` | `V3ServerActiveKeyControlBound` → `V3ServerActiveKeyControlPublished` | anchored | publish_startup_record<br/><small>routecodex-v3-server/src/active_key_control.rs</small> | V3ActiveKeyControlPaths::with_write_until<br/><small>routecodex-v3-config/src/active_key_control_storage.rs</small> | `v3.config_interpreter_contract` |
| `v3-active-control-storage-remove` | `V3ServerActiveKeyControlPublished` → `V3ServerActiveKeyControlClosed` | anchored | remove_owned_record_until<br/><small>routecodex-v3-server/src/active_key_control.rs</small> | V3ActiveKeyControlPaths::with_write_until<br/><small>routecodex-v3-config/src/active_key_control_storage.rs</small> | `v3.config_interpreter_contract` |
| `v3-active-control-storage-read` | `V3ServerActiveKeyControlPublished` → `V3AdminSelectionControlForwarded` | anchored | send_selection_control<br/><small>routecodex-v3-admin/src/api/routes.rs</small> | V3ActiveKeyControlPaths::read_until<br/><small>routecodex-v3-config/src/active_key_control_storage.rs</small> | `v3.config_interpreter_contract` |
| `v3-active-control-partial-release` | `V3ServerActiveKeyControlPublished` → `V3ServerActiveKeyControlClosed` | anchored | V3ServerAggregateHandle::shutdown_listener_ports<br/><small>routecodex-v3-server/src/lib.rs</small> | ActiveKeyControlOwner::close_until<br/><small>routecodex-v3-server/src/lib.rs</small> | `v3.config_server_full_function` |
| `v3-active-control-managed-release` | `V3ServerActiveKeyControlPublished` → `V3ServerActiveKeyControlClosed` | anchored | run_managed_control_loop<br/><small>routecodex-v3-lifecycle/src/control_plane.rs</small> | V3ServerAggregateHandle::shutdown_listener_ports<br/><small>routecodex-v3-server/src/lib.rs</small> | `v3.managed_server_lifecycle` |
| `v3-active-control-drop-try` | `V3ServerActiveKeyControlPublished` → `V3ServerActiveKeyControlClosed` | anchored | ActiveKeyControlOwner::drop<br/><small>routecodex-v3-server/src/lib.rs</small> | try_remove_owned_record<br/><small>routecodex-v3-server/src/active_key_control.rs</small> | `v3.config_server_full_function` |

## v3.active_key_control_exec_handoff

Borrowed managed exec retains original controls until verified successor adoption gives Server exact inherited ownership.

Owner feature: `v3.config_server_full_function`

```mermaid
flowchart TD
  subgraph c_1_v3_active_key_control_exec_handoff_m_v3_lifecycle["v3-lifecycle"]
    c_1_v3_active_key_control_exec_handoff_2["v3-lifecycle<br/>restart_managed_runtime_in_place<br/><small>routecodex-v3-lifecycle/src/control_plane.rs</small>"]
    c_1_v3_active_key_control_exec_handoff_3["v3-lifecycle<br/>V3ManagedLifecycle::run_managed_child_with_declaration<br/><small>routecodex-v3-lifecycle/src/lib.rs</small>"]
    c_1_v3_active_key_control_exec_handoff_8["v3-lifecycle<br/>finish_failed_front_control_handoff<br/><small>routecodex-v3-lifecycle/src/active_key_startup.rs</small>"]
    c_1_v3_active_key_control_exec_handoff_10["v3-lifecycle<br/>recover_exited_front_control_handoff<br/><small>routecodex-v3-lifecycle/src/active_key_startup.rs</small>"]
    c_1_v3_active_key_control_exec_handoff_12["v3-lifecycle<br/>normalize_previous_release_handoff<br/><small>routecodex-v3-lifecycle/src/exec_restart.rs</small>"]
    c_1_v3_active_key_control_exec_handoff_13["v3-lifecycle<br/>close_failed_aggregate<br/><small>routecodex-v3-lifecycle/src/control_plane.rs</small>"]
  end
  subgraph c_1_v3_active_key_control_exec_handoff_m_v3_server["v3-server"]
    c_1_v3_active_key_control_exec_handoff_0["v3-server<br/>V3ServerAggregateHandle::prepare_exec_attempt<br/><small>routecodex-v3-server/src/lib.rs</small>"]
    c_1_v3_active_key_control_exec_handoff_1["v3-server<br/>V3ServerAggregateHandle::exact_active_key_custody<br/><small>routecodex-v3-server/src/lib.rs</small>"]
    c_1_v3_active_key_control_exec_handoff_4["v3-server<br/>spawn_v3_server_aggregate_for_managed_startup<br/><small>routecodex-v3-server/src/lib.rs</small>"]
    c_1_v3_active_key_control_exec_handoff_5["v3-server<br/>spawn_v3_server_aggregate_with_health_dependencies<br/><small>routecodex-v3-server/src/lib.rs</small>"]
    c_1_v3_active_key_control_exec_handoff_6["v3-server<br/>retire_inherited_record_until<br/><small>routecodex-v3-server/src/active_key_control.rs</small>"]
    c_1_v3_active_key_control_exec_handoff_7["v3-server<br/>publish_startup_record<br/><small>routecodex-v3-server/src/active_key_control.rs</small>"]
    c_1_v3_active_key_control_exec_handoff_9["v3-server<br/>V3ActiveKeyControlExecHandoff::retire_failed_startup<br/><small>routecodex-v3-server/src/active_key_control.rs</small>"]
    c_1_v3_active_key_control_exec_handoff_11["v3-server<br/>V3ActiveKeyControlExecHandoff::retire_after_managed_exit<br/><small>routecodex-v3-server/src/active_key_control.rs</small>"]
    c_1_v3_active_key_control_exec_handoff_14["v3-server<br/>V3ServerAggregateHandle::close_active_key_controls<br/><small>routecodex-v3-server/src/lib.rs</small>"]
  end
  c_1_v3_active_key_control_exec_handoff_0 -->|v3-active-control-exec-capture<br/>V3ServerAggregateHandle → V3ServerExecPreparation| c_1_v3_active_key_control_exec_handoff_1
  c_1_v3_active_key_control_exec_handoff_2 -->|v3-active-control-exec-prepare<br/>V3ManagedRestartPlan → V3ServerExecPreparation| c_1_v3_active_key_control_exec_handoff_0
  c_1_v3_active_key_control_exec_handoff_3 -->|v3-active-control-exec-adopt<br/>V3ManagedExecOwnerAdopted → V3ServerActiveKeyControlPublished| c_1_v3_active_key_control_exec_handoff_4
  c_1_v3_active_key_control_exec_handoff_5 -->|v3-active-control-exec-retire<br/>V3ManagedExecOwnerAdopted → V3ServerActiveKeyControlClosed| c_1_v3_active_key_control_exec_handoff_6
  c_1_v3_active_key_control_exec_handoff_5 -->|v3-active-control-record-only-publish<br/>V3ServerActiveKeyControlBound → V3ServerActiveKeyControlPublished| c_1_v3_active_key_control_exec_handoff_7
  c_1_v3_active_key_control_exec_handoff_8 -->|v3-active-control-exec-fatal-retire<br/>V3ManagedExecOwnerAdopted → V3ServerActiveKeyControlClosed| c_1_v3_active_key_control_exec_handoff_9
  c_1_v3_active_key_control_exec_handoff_10 -->|v3-active-control-fresh-recovery<br/>V3LifecycleRestartPrepared → V3ServerActiveKeyControlClosed| c_1_v3_active_key_control_exec_handoff_11
  c_1_v3_active_key_control_exec_handoff_10 -->|v3-active-control-legacy-normalization<br/>V3LifecycleRestartPrepared → V3ManagedExecOwnerAdopted| c_1_v3_active_key_control_exec_handoff_12
  c_1_v3_active_key_control_exec_handoff_13 -->|v3-active-control-failed-close<br/>V3ManagedExecOwnerAdopted → V3ServerActiveKeyControlClosed| c_1_v3_active_key_control_exec_handoff_14
```

| Step | Node edge | Status | Caller | Callee | Owner |
| --- | --- | --- | --- | --- | --- |
| `v3-active-control-exec-capture` | `V3ServerAggregateHandle` → `V3ServerExecPreparation` | anchored | V3ServerAggregateHandle::prepare_exec_attempt<br/><small>routecodex-v3-server/src/lib.rs</small> | V3ServerAggregateHandle::exact_active_key_custody<br/><small>routecodex-v3-server/src/lib.rs</small> | `v3.config_server_full_function` |
| `v3-active-control-exec-prepare` | `V3ManagedRestartPlan` → `V3ServerExecPreparation` | anchored | restart_managed_runtime_in_place<br/><small>routecodex-v3-lifecycle/src/control_plane.rs</small> | V3ServerAggregateHandle::prepare_exec_attempt<br/><small>routecodex-v3-server/src/lib.rs</small> | `v3.managed_server_lifecycle` |
| `v3-active-control-exec-adopt` | `V3ManagedExecOwnerAdopted` → `V3ServerActiveKeyControlPublished` | anchored | V3ManagedLifecycle::run_managed_child_with_declaration<br/><small>routecodex-v3-lifecycle/src/lib.rs</small> | spawn_v3_server_aggregate_for_managed_startup<br/><small>routecodex-v3-server/src/lib.rs</small> | `v3.managed_server_lifecycle` |
| `v3-active-control-exec-retire` | `V3ManagedExecOwnerAdopted` → `V3ServerActiveKeyControlClosed` | anchored | spawn_v3_server_aggregate_with_health_dependencies<br/><small>routecodex-v3-server/src/lib.rs</small> | retire_inherited_record_until<br/><small>routecodex-v3-server/src/active_key_control.rs</small> | `v3.config_server_full_function` |
| `v3-active-control-record-only-publish` | `V3ServerActiveKeyControlBound` → `V3ServerActiveKeyControlPublished` | anchored | spawn_v3_server_aggregate_with_health_dependencies<br/><small>routecodex-v3-server/src/lib.rs</small> | publish_startup_record<br/><small>routecodex-v3-server/src/active_key_control.rs</small> | `v3.config_server_full_function` |
| `v3-active-control-exec-fatal-retire` | `V3ManagedExecOwnerAdopted` → `V3ServerActiveKeyControlClosed` | anchored | finish_failed_front_control_handoff<br/><small>routecodex-v3-lifecycle/src/active_key_startup.rs</small> | V3ActiveKeyControlExecHandoff::retire_failed_startup<br/><small>routecodex-v3-server/src/active_key_control.rs</small> | `v3.managed_server_lifecycle` |
| `v3-active-control-fresh-recovery` | `V3LifecycleRestartPrepared` → `V3ServerActiveKeyControlClosed` | anchored | recover_exited_front_control_handoff<br/><small>routecodex-v3-lifecycle/src/active_key_startup.rs</small> | V3ActiveKeyControlExecHandoff::retire_after_managed_exit<br/><small>routecodex-v3-server/src/active_key_control.rs</small> | `v3.managed_server_lifecycle` |
| `v3-active-control-legacy-normalization` | `V3LifecycleRestartPrepared` → `V3ManagedExecOwnerAdopted` | anchored | recover_exited_front_control_handoff<br/><small>routecodex-v3-lifecycle/src/active_key_startup.rs</small> | normalize_previous_release_handoff<br/><small>routecodex-v3-lifecycle/src/exec_restart.rs</small> | `v3.managed_server_lifecycle` |
| `v3-active-control-failed-close` | `V3ManagedExecOwnerAdopted` → `V3ServerActiveKeyControlClosed` | anchored | close_failed_aggregate<br/><small>routecodex-v3-lifecycle/src/control_plane.rs</small> | V3ServerAggregateHandle::close_active_key_controls<br/><small>routecodex-v3-server/src/lib.rs</small> | `v3.managed_server_lifecycle` |

## v3.rcc_internal_hooks_sidecar

Optional RouteCodex lifecycle starts the installed rccv3-hooksd; the daemon uses only the default Codex App Server socket for session status, send, and continuation evidence.

Owner feature: `v3.rcc_internal_hooks_sidecar`

```mermaid
flowchart TD
  subgraph c_2_v3_rcc_internal_hooks_sidecar_m_routecodex_v3_hooks["routecodex-v3-hooks"]
    c_2_v3_rcc_internal_hooks_sidecar_2["routecodex-v3-hooks<br/>ControlServer::with_native_sockets_handlers_and_state<br/><small>routecodex-v3-hooks/src/control.rs</small>"]
    c_2_v3_rcc_internal_hooks_sidecar_3["routecodex-v3-hooks<br/>handle_control_request<br/><small>routecodex-v3-hooks/src/control.rs</small>"]
    c_2_v3_rcc_internal_hooks_sidecar_4["routecodex-v3-hooks<br/>HooksSidecarCore::forward<br/><small>routecodex-v3-hooks/src/lib.rs</small>"]
    c_2_v3_rcc_internal_hooks_sidecar_5["routecodex-v3-hooks<br/>HooksSidecarCore::send_to_target<br/><small>routecodex-v3-hooks/src/lib.rs</small>"]
    c_2_v3_rcc_internal_hooks_sidecar_6["routecodex-v3-hooks<br/>NativeAppServerTransport::send_message<br/><small>routecodex-v3-hooks/src/appserver.rs</small>"]
    c_2_v3_rcc_internal_hooks_sidecar_7["routecodex-v3-hooks<br/>NativeAppServerTransport::session_status<br/><small>routecodex-v3-hooks/src/appserver.rs</small>"]
    c_2_v3_rcc_internal_hooks_sidecar_8["routecodex-v3-hooks<br/>timer_tick<br/><small>routecodex-v3-hooks/src/control.rs</small>"]
    c_2_v3_rcc_internal_hooks_sidecar_9["routecodex-v3-hooks<br/>HooksSidecarCore::run_due_schedules<br/><small>routecodex-v3-hooks/src/lib.rs</small>"]
    c_2_v3_rcc_internal_hooks_sidecar_10["routecodex-v3-hooks<br/>HooksSidecarCore::dispatch_hook_event<br/><small>routecodex-v3-hooks/src/lib.rs</small>"]
    c_2_v3_rcc_internal_hooks_sidecar_11["routecodex-v3-hooks<br/>HookRegistry::dispatch<br/><small>routecodex-v3-hooks/src/lib.rs</small>"]
  end
  subgraph c_2_v3_rcc_internal_hooks_sidecar_m_v3_lifecycle["v3-lifecycle"]
    c_2_v3_rcc_internal_hooks_sidecar_0["v3-lifecycle<br/>start_configured_hooks_sidecar<br/><small>routecodex-v3-lifecycle/src/hooks_sidecar.rs</small>"]
    c_2_v3_rcc_internal_hooks_sidecar_1["v3-lifecycle<br/>hooks_runtime_mode<br/><small>routecodex-v3-lifecycle/src/hooks_sidecar.rs</small>"]
  end
  c_2_v3_rcc_internal_hooks_sidecar_0 -->|v3-hooks-sidecar-life-01<br/>V3Lifecycle04ChildSpawned → V3HooksInstallRecord| c_2_v3_rcc_internal_hooks_sidecar_1
  c_2_v3_rcc_internal_hooks_sidecar_0 -->|v3-hooks-sidecar-life-02<br/>V3HooksInstallRecord → ControlServer| c_2_v3_rcc_internal_hooks_sidecar_2
  c_2_v3_rcc_internal_hooks_sidecar_3 -->|v3-hooks-sidecar-forward-01<br/>ControlServer → HooksSidecarCore| c_2_v3_rcc_internal_hooks_sidecar_4
  c_2_v3_rcc_internal_hooks_sidecar_5 -->|v3-hooks-sidecar-native-01<br/>HooksSidecarCore → NativeAppServerTransport| c_2_v3_rcc_internal_hooks_sidecar_6
  c_2_v3_rcc_internal_hooks_sidecar_3 -->|v3-hooks-sidecar-status-01<br/>ControlServer → NativeAppServerTransport| c_2_v3_rcc_internal_hooks_sidecar_7
  c_2_v3_rcc_internal_hooks_sidecar_8 -->|v3-hooks-sidecar-timer-01<br/>ControlServer → HooksSidecarCore| c_2_v3_rcc_internal_hooks_sidecar_9
  c_2_v3_rcc_internal_hooks_sidecar_10 -->|v3-hooks-sidecar-hook-01<br/>HooksSidecarCore → HookRegistry| c_2_v3_rcc_internal_hooks_sidecar_11
```

| Step | Node edge | Status | Caller | Callee | Owner |
| --- | --- | --- | --- | --- | --- |
| `v3-hooks-sidecar-life-01` | `V3Lifecycle04ChildSpawned` → `V3HooksInstallRecord` | as_is_bound | start_configured_hooks_sidecar<br/><small>routecodex-v3-lifecycle/src/hooks_sidecar.rs</small> | hooks_runtime_mode<br/><small>routecodex-v3-lifecycle/src/hooks_sidecar.rs</small> | `v3.rcc_internal_hooks_sidecar` |
| `v3-hooks-sidecar-life-02` | `V3HooksInstallRecord` → `ControlServer` | as_is_bound | start_configured_hooks_sidecar<br/><small>routecodex-v3-lifecycle/src/hooks_sidecar.rs</small> | ControlServer::with_native_sockets_handlers_and_state<br/><small>routecodex-v3-hooks/src/control.rs</small> | `v3.rcc_internal_hooks_sidecar` |
| `v3-hooks-sidecar-forward-01` | `ControlServer` → `HooksSidecarCore` | as_is_bound | handle_control_request<br/><small>routecodex-v3-hooks/src/control.rs</small> | HooksSidecarCore::forward<br/><small>routecodex-v3-hooks/src/lib.rs</small> | `v3.rcc_internal_hooks_sidecar` |
| `v3-hooks-sidecar-native-01` | `HooksSidecarCore` → `NativeAppServerTransport` | obsolete | HooksSidecarCore::send_to_target<br/><small>routecodex-v3-hooks/src/lib.rs</small> | NativeAppServerTransport::send_message<br/><small>routecodex-v3-hooks/src/appserver.rs</small> | `v3.rcc_internal_hooks_sidecar` |
| `v3-hooks-sidecar-status-01` | `ControlServer` → `NativeAppServerTransport` | obsolete | handle_control_request<br/><small>routecodex-v3-hooks/src/control.rs</small> | NativeAppServerTransport::session_status<br/><small>routecodex-v3-hooks/src/appserver.rs</small> | `v3.rcc_internal_hooks_sidecar` |
| `v3-hooks-sidecar-timer-01` | `ControlServer` → `HooksSidecarCore` | as_is_bound | timer_tick<br/><small>routecodex-v3-hooks/src/control.rs</small> | HooksSidecarCore::run_due_schedules<br/><small>routecodex-v3-hooks/src/lib.rs</small> | `v3.rcc_internal_hooks_sidecar` |
| `v3-hooks-sidecar-hook-01` | `HooksSidecarCore` → `HookRegistry` | obsolete | HooksSidecarCore::dispatch_hook_event<br/><small>routecodex-v3-hooks/src/lib.rs</small> | HookRegistry::dispatch<br/><small>routecodex-v3-hooks/src/lib.rs</small> | `v3.rcc_internal_hooks_sidecar` |

## v3.provider_global_cooldown_persistence

Provider cooldown state is loaded before listeners bind, persisted on provider health mutation, and probed once after ready before re-admission.

Owner feature: `v3.provider_global_cooldown_persistence`

```mermaid
flowchart TD
  subgraph c_3_v3_provider_global_cooldown_persistence_m_v3_provider_responses["v3-provider-responses"]
    c_3_v3_provider_global_cooldown_persistence_1["v3-provider-responses<br/>V3ProviderHealthStore::from_manifest<br/><small>routecodex-v3-provider-responses/src/health.rs</small>"]
    c_3_v3_provider_global_cooldown_persistence_2["v3-provider-responses<br/>start_provider_health_persistence<br/><small>routecodex-v3-provider-responses/src/health/persistence.rs</small>"]
    c_3_v3_provider_global_cooldown_persistence_3["v3-provider-responses<br/>V3ProviderCooldownCoordinator::load<br/><small>routecodex-v3-provider-responses/src/global_cooldown.rs</small>"]
  end
  subgraph c_3_v3_provider_global_cooldown_persistence_m_v3_runtime["v3-runtime"]
    c_3_v3_provider_global_cooldown_persistence_0["v3-runtime<br/>V3ProviderFailureRuntimeHealth::from_manifest<br/><small>routecodex-v3-runtime/src/provider_failure_runtime_policy.rs</small>"]
    c_3_v3_provider_global_cooldown_persistence_5["v3-runtime<br/>V3ProviderFailureRuntimeHealth::aggregate_provider_probe_lifecycle<br/><small>routecodex-v3-runtime/src/provider_failure_runtime_policy/probe_lifecycle.rs</small>"]
  end
  subgraph c_3_v3_provider_global_cooldown_persistence_m_v3_server["v3-server"]
    c_3_v3_provider_global_cooldown_persistence_4["v3-server<br/>AggregateProbeLifecycle::start<br/><small>routecodex-v3-server/src/aggregate_probe_lifecycle.rs</small>"]
  end
  c_3_v3_provider_global_cooldown_persistence_0 -->|v3-provider-global-cooldown-01<br/>V3Config05ManifestPublished → V3ProviderHealthStore| c_3_v3_provider_global_cooldown_persistence_1
  c_3_v3_provider_global_cooldown_persistence_2 -->|v3-provider-global-cooldown-02<br/>V3ProviderHealthStore → V3ProviderCooldownCoordinator| c_3_v3_provider_global_cooldown_persistence_3
  c_3_v3_provider_global_cooldown_persistence_4 -->|v3-provider-global-cooldown-03<br/>V3ServerStartup01ListenerSetPreflight → V3ProviderHealthStore| c_3_v3_provider_global_cooldown_persistence_5
```

| Step | Node edge | Status | Caller | Callee | Owner |
| --- | --- | --- | --- | --- | --- |
| `v3-provider-global-cooldown-01` | `V3Config05ManifestPublished` → `V3ProviderHealthStore` | as_is_bound | V3ProviderFailureRuntimeHealth::from_manifest<br/><small>routecodex-v3-runtime/src/provider_failure_runtime_policy.rs</small> | V3ProviderHealthStore::from_manifest<br/><small>routecodex-v3-provider-responses/src/health.rs</small> | `v3.provider_global_cooldown_persistence` |
| `v3-provider-global-cooldown-02` | `V3ProviderHealthStore` → `V3ProviderCooldownCoordinator` | anchored | start_provider_health_persistence<br/><small>routecodex-v3-provider-responses/src/health/persistence.rs</small> | V3ProviderCooldownCoordinator::load<br/><small>routecodex-v3-provider-responses/src/global_cooldown.rs</small> | `v3.provider_global_cooldown_persistence` |
| `v3-provider-global-cooldown-03` | `V3ServerStartup01ListenerSetPreflight` → `V3ProviderHealthStore` | anchored | AggregateProbeLifecycle::start<br/><small>routecodex-v3-server/src/aggregate_probe_lifecycle.rs</small> | V3ProviderFailureRuntimeHealth::aggregate_provider_probe_lifecycle<br/><small>routecodex-v3-runtime/src/provider_failure_runtime_policy/probe_lifecycle.rs</small> | `v3.provider_global_cooldown_persistence` |

## v3.provider_key_health_model_granularity

Runtime passes the exact provider, auth alias, and model identity to the Provider-owned key health store; each identity starts at neutral score 100, every scored event clamps to 0..150, score zero admits an exact-identity cooldown, and Target reads only the resulting per-model scheduling projection.

Owner feature: `v3.provider_key_health_model_granularity`

```mermaid
flowchart TD
  subgraph c_4_v3_provider_key_health_model_granularity_m_v3_error["v3-error"]
    c_4_v3_provider_key_health_model_granularity_1["v3-error<br/>build_v3_provider_failure_action_from_v3_error_02<br/><small>routecodex-v3-error/src/subscription.rs</small>"]
  end
  subgraph c_4_v3_provider_key_health_model_granularity_m_v3_provider_responses["v3-provider-responses"]
    c_4_v3_provider_key_health_model_granularity_3["v3-provider-responses<br/>V3ProviderHealthStore::record_provider_failure_action<br/><small>routecodex-v3-provider-responses/src/health.rs</small>"]
    c_4_v3_provider_key_health_model_granularity_5["v3-provider-responses<br/>V3ProviderSchedulingReader::scheduling_projection<br/><small>routecodex-v3-provider-responses/src/health.rs</small>"]
  end
  subgraph c_4_v3_provider_key_health_model_granularity_m_v3_runtime["v3-runtime"]
    c_4_v3_provider_key_health_model_granularity_0["v3-runtime<br/>V3ProviderFailureRuntimeHealth::record_provider_failure_record_from_source<br/><small>routecodex-v3-runtime/src/provider_failure_runtime_policy.rs</small>"]
    c_4_v3_provider_key_health_model_granularity_2["v3-runtime<br/>V3ProviderFailureRuntimeHealth::record_provider_key_failure_action<br/><small>routecodex-v3-runtime/src/provider_failure_runtime_policy.rs</small>"]
  end
  subgraph c_4_v3_provider_key_health_model_granularity_m_v3_target["v3-target"]
    c_4_v3_provider_key_health_model_granularity_4["v3-target<br/>V3TargetInterpreter::select_available_with_health<br/><small>routecodex-v3-target/src/lib.rs</small>"]
  end
  c_4_v3_provider_key_health_model_granularity_0 -->|v3-provider-key-health-model-01<br/>V3Error02Classified → V3ProviderFailureAction| c_4_v3_provider_key_health_model_granularity_1
  c_4_v3_provider_key_health_model_granularity_2 -->|v3-provider-key-health-model-02<br/>V3ProviderFailureAction → V3ProviderHealthStore| c_4_v3_provider_key_health_model_granularity_3
  c_4_v3_provider_key_health_model_granularity_4 -->|v3-provider-key-health-model-03<br/>V3Target09CandidateSetExpanded → V3Target10ConcreteProviderSelected| c_4_v3_provider_key_health_model_granularity_5
```

| Step | Node edge | Status | Caller | Callee | Owner |
| --- | --- | --- | --- | --- | --- |
| `v3-provider-key-health-model-01` | `V3Error02Classified` → `V3ProviderFailureAction` | anchored | V3ProviderFailureRuntimeHealth::record_provider_failure_record_from_source<br/><small>routecodex-v3-runtime/src/provider_failure_runtime_policy.rs</small> | build_v3_provider_failure_action_from_v3_error_02<br/><small>routecodex-v3-error/src/subscription.rs</small> | `v3.debug_error_foundation` |
| `v3-provider-key-health-model-02` | `V3ProviderFailureAction` → `V3ProviderHealthStore` | anchored | V3ProviderFailureRuntimeHealth::record_provider_key_failure_action<br/><small>routecodex-v3-runtime/src/provider_failure_runtime_policy.rs</small> | V3ProviderHealthStore::record_provider_failure_action<br/><small>routecodex-v3-provider-responses/src/health.rs</small> | `v3.provider_key_health_model_granularity` |
| `v3-provider-key-health-model-03` | `V3Target09CandidateSetExpanded` → `V3Target10ConcreteProviderSelected` | anchored | V3TargetInterpreter::select_available_with_health<br/><small>routecodex-v3-target/src/lib.rs</small> | V3ProviderSchedulingReader::scheduling_projection<br/><small>routecodex-v3-provider-responses/src/health.rs</small> | `v3.virtual_router_target_interpreter` |

## v3.provider_oauth_credentials.mainline

Config compiles typed OAuth declarations without reading credentials; Provider resolves the declared source and store, refreshes only when the access token is due, and keeps HTTP refresh in the Provider transport owner.

Owner feature: `v3.provider_oauth_credentials`

```mermaid
flowchart TD
  subgraph c_5_v3_provider_oauth_credentials_mainline_m_routecodex_v3_oauth["routecodex-v3-oauth"]
    c_5_v3_provider_oauth_credentials_mainline_6["routecodex-v3-oauth<br/>resolve_oauth_access_token_with_client<br/><small>routecodex-v3-oauth/src/resolver.rs</small>"]
    c_5_v3_provider_oauth_credentials_mainline_9["routecodex-v3-oauth<br/>read_source<br/><small>routecodex-v3-oauth/src/resolver.rs</small>"]
    c_5_v3_provider_oauth_credentials_mainline_10["routecodex-v3-oauth<br/>read_store_or_initialize<br/><small>routecodex-v3-oauth/src/resolver.rs</small>"]
    c_5_v3_provider_oauth_credentials_mainline_11["routecodex-v3-oauth<br/>refresh_credential<br/><small>routecodex-v3-oauth/src/resolver.rs</small>"]
    c_5_v3_provider_oauth_credentials_mainline_12["routecodex-v3-oauth<br/>V3OAuthRefreshClient::refresh<br/><small>routecodex-v3-oauth/src/resolver.rs</small>"]
  end
  subgraph c_5_v3_provider_oauth_credentials_mainline_m_v3_config["v3-config"]
    c_5_v3_provider_oauth_credentials_mainline_0["v3-config<br/>compile_auth<br/><small>routecodex-v3-config/src/validate/auth.rs</small>"]
    c_5_v3_provider_oauth_credentials_mainline_1["v3-config<br/>compile_oauth_auth_entry<br/><small>routecodex-v3-config/src/validate/auth.rs</small>"]
  end
  subgraph c_5_v3_provider_oauth_credentials_mainline_m_v3_provider_responses["v3-provider-responses"]
    c_5_v3_provider_oauth_credentials_mainline_2["v3-provider-responses<br/>v3_provider_auth_secret_handle_from_declaration_fields<br/><small>routecodex-v3-provider-responses/src/wire.rs</small>"]
    c_5_v3_provider_oauth_credentials_mainline_3["v3-provider-responses<br/>V3ProviderAuthSecretHandle::OAuth<br/><small>routecodex-v3-provider-responses/src/wire.rs</small>"]
    c_5_v3_provider_oauth_credentials_mainline_4["v3-provider-responses<br/>resolve_secret<br/><small>routecodex-v3-provider-responses/src/provider_auth.rs</small>"]
    c_5_v3_provider_oauth_credentials_mainline_5["v3-provider-responses<br/>resolve_oauth_access_token_with_reqwest<br/><small>routecodex-v3-provider-responses/src/shared.rs</small>"]
    c_5_v3_provider_oauth_credentials_mainline_13["v3-provider-responses<br/>V3ProviderError::OAuthCredential<br/><small>routecodex-v3-provider-responses/src/provider_auth.rs</small>"]
  end
  subgraph c_5_v3_provider_oauth_credentials_mainline_m_v3_runtime["v3-runtime"]
    c_5_v3_provider_oauth_credentials_mainline_14["v3-runtime<br/>build_v3_error_01_source_raised_internal<br/><small>routecodex-v3-runtime/src/hooks.rs</small>"]
  end
  subgraph c_5_v3_provider_oauth_credentials_mainline_m_v3_target["v3-target"]
    c_5_v3_provider_oauth_credentials_mainline_7["v3-target<br/>expand_provider<br/><small>routecodex-v3-target/src/lib.rs</small>"]
    c_5_v3_provider_oauth_credentials_mainline_8["v3-target<br/>V3TargetCandidate<br/><small>routecodex-v3-target/src/lib.rs</small>"]
  end
  c_5_v3_provider_oauth_credentials_mainline_0 -->|v3-oauth-01<br/>V3ProviderOAuthAuthoring → V3ProviderOAuthDeclaration| c_5_v3_provider_oauth_credentials_mainline_1
  c_5_v3_provider_oauth_credentials_mainline_2 -->|v3-oauth-02<br/>V3ProviderOAuthDeclaration → V3ProviderOAuthSecretHandle| c_5_v3_provider_oauth_credentials_mainline_3
  c_5_v3_provider_oauth_credentials_mainline_4 -->|v3-oauth-03<br/>V3ProviderOAuthSecretHandle → V3ProviderOAuthAccessToken| c_5_v3_provider_oauth_credentials_mainline_5
  c_5_v3_provider_oauth_credentials_mainline_5 -->|v3-oauth-04<br/>V3ProviderOAuthAccessToken → V3Transport13ResponsesHttpRequest| c_5_v3_provider_oauth_credentials_mainline_6
  c_5_v3_provider_oauth_credentials_mainline_7 -->|v3-oauth-05<br/>V3ProviderOAuthDeclaration → V3TargetCandidate| c_5_v3_provider_oauth_credentials_mainline_8
  c_5_v3_provider_oauth_credentials_mainline_6 -->|v3-oauth-06<br/>V3ProviderOAuthSecretHandle → V3OAuthSourceCredential| c_5_v3_provider_oauth_credentials_mainline_9
  c_5_v3_provider_oauth_credentials_mainline_6 -->|v3-oauth-07<br/>V3OAuthSourceCredential → V3OAuthCredentialStore| c_5_v3_provider_oauth_credentials_mainline_10
  c_5_v3_provider_oauth_credentials_mainline_11 -->|v3-oauth-08<br/>V3OAuthCredentialStore → V3OAuthRefreshRequest| c_5_v3_provider_oauth_credentials_mainline_12
  c_5_v3_provider_oauth_credentials_mainline_13 -->|v3-oauth-09<br/>V3OAuthError → V3Error01SourceRaised| c_5_v3_provider_oauth_credentials_mainline_14
```

| Step | Node edge | Status | Caller | Callee | Owner |
| --- | --- | --- | --- | --- | --- |
| `v3-oauth-01` | `V3ProviderOAuthAuthoring` → `V3ProviderOAuthDeclaration` | anchored | compile_auth<br/><small>routecodex-v3-config/src/validate/auth.rs</small> | compile_oauth_auth_entry<br/><small>routecodex-v3-config/src/validate/auth.rs</small> | `v3.provider_oauth_credentials` |
| `v3-oauth-02` | `V3ProviderOAuthDeclaration` → `V3ProviderOAuthSecretHandle` | anchored | v3_provider_auth_secret_handle_from_declaration_fields<br/><small>routecodex-v3-provider-responses/src/wire.rs</small> | V3ProviderAuthSecretHandle::OAuth<br/><small>routecodex-v3-provider-responses/src/wire.rs</small> | `v3.provider_oauth_credentials` |
| `v3-oauth-03` | `V3ProviderOAuthSecretHandle` → `V3ProviderOAuthAccessToken` | anchored | resolve_secret<br/><small>routecodex-v3-provider-responses/src/provider_auth.rs</small> | resolve_oauth_access_token_with_reqwest<br/><small>routecodex-v3-provider-responses/src/shared.rs</small> | `v3.provider_oauth_credentials` |
| `v3-oauth-04` | `V3ProviderOAuthAccessToken` → `V3Transport13ResponsesHttpRequest` | anchored | resolve_oauth_access_token_with_reqwest<br/><small>routecodex-v3-provider-responses/src/shared.rs</small> | resolve_oauth_access_token_with_client<br/><small>routecodex-v3-oauth/src/resolver.rs</small> | `v3.provider_oauth_credentials` |
| `v3-oauth-05` | `V3ProviderOAuthDeclaration` → `V3TargetCandidate` | anchored | expand_provider<br/><small>routecodex-v3-target/src/lib.rs</small> | V3TargetCandidate<br/><small>routecodex-v3-target/src/lib.rs</small> | `v3.provider_oauth_credentials` |
| `v3-oauth-06` | `V3ProviderOAuthSecretHandle` → `V3OAuthSourceCredential` | anchored | resolve_oauth_access_token_with_client<br/><small>routecodex-v3-oauth/src/resolver.rs</small> | read_source<br/><small>routecodex-v3-oauth/src/resolver.rs</small> | `v3.provider_oauth_credentials` |
| `v3-oauth-07` | `V3OAuthSourceCredential` → `V3OAuthCredentialStore` | anchored | resolve_oauth_access_token_with_client<br/><small>routecodex-v3-oauth/src/resolver.rs</small> | read_store_or_initialize<br/><small>routecodex-v3-oauth/src/resolver.rs</small> | `v3.provider_oauth_credentials` |
| `v3-oauth-08` | `V3OAuthCredentialStore` → `V3OAuthRefreshRequest` | anchored | refresh_credential<br/><small>routecodex-v3-oauth/src/resolver.rs</small> | V3OAuthRefreshClient::refresh<br/><small>routecodex-v3-oauth/src/resolver.rs</small> | `v3.provider_oauth_credentials` |
| `v3-oauth-09` | `V3OAuthError` → `V3Error01SourceRaised` | anchored | V3ProviderError::OAuthCredential<br/><small>routecodex-v3-provider-responses/src/provider_auth.rs</small> | build_v3_error_01_source_raised_internal<br/><small>routecodex-v3-runtime/src/hooks.rs</small> | `v3.provider_oauth_credentials` |

## v3.global_binary_install

The isolated Cargo build embeds the RouteCodex version, atomically publishes one Rust binary to the user bin directory, then creates same-directory command aliases without release snapshots.

Owner feature: `v3.global_binary_install`

```mermaid
flowchart TD
  subgraph c_6_v3_global_binary_install_m_v3_scripts["v3/scripts"]
    c_6_v3_global_binary_install_0["v3/scripts<br/>buildV3Cli<br/><small>v3/scripts/install-cli.mjs</small>"]
    c_6_v3_global_binary_install_1["v3/scripts<br/>runInterruptibleCommand<br/><small>v3/scripts/install-cli.mjs</small>"]
  end
  c_6_v3_global_binary_install_0 -->|v3-install-01<br/>V3Install01SourceVersionResolved → V3Install02RustBinaryBuilt| c_6_v3_global_binary_install_1
```

| Step | Node edge | Status | Caller | Callee | Owner |
| --- | --- | --- | --- | --- | --- |
| `v3-install-01` | `V3Install01SourceVersionResolved` → `V3Install02RustBinaryBuilt` | anchored | buildV3Cli<br/><small>v3/scripts/install-cli.mjs</small> | runInterruptibleCommand<br/><small>v3/scripts/install-cli.mjs</small> | `v3.global_binary_install` |

## v3.direct.request_key_hooks

Direct request projection exposes typed mounts for system, developer, and tools keys; Relay JSON remains owned by req_inbound and req_chatprocess governance.

Owner feature: `v3.direct.request_key_hooks`

```mermaid
flowchart TD
  subgraph c_7_v3_direct_request_key_hooks_m_v3_runtime["v3-runtime"]
    c_7_v3_direct_request_key_hooks_0["v3-runtime<br/>responses_direct_request_projection_hook<br/><small>routecodex-v3-runtime/src/hooks.rs</small>"]
    c_7_v3_direct_request_key_hooks_1["v3-runtime<br/>apply_v3_direct_request_key_hook<br/><small>routecodex-v3-runtime/src/kernel/direct_request_key_hooks.rs</small>"]
    c_7_v3_direct_request_key_hooks_2["v3-runtime<br/>responses_direct_request_projection_hook_with_key_catalog<br/><small>routecodex-v3-runtime/src/hooks.rs</small>"]
    c_7_v3_direct_request_key_hooks_3["v3-runtime<br/>apply_v3_direct_request_key_hook_with_catalog<br/><small>routecodex-v3-runtime/src/hooks.rs</small>"]
    c_7_v3_direct_request_key_hooks_4["v3-runtime<br/>chat_direct_request_projection_hook<br/><small>routecodex-v3-runtime/src/hooks.rs</small>"]
    c_7_v3_direct_request_key_hooks_5["v3-runtime<br/>execute_v3_direct_runtime_kernel_core_with_key_catalog<br/><small>routecodex-v3-runtime/src/kernel/v3_direct_core.rs</small>"]
    c_7_v3_direct_request_key_hooks_6["v3-runtime<br/>V3DirectOutboundHooks::run<br/><small>routecodex-v3-runtime/src/operation_runner/provider_request.rs</small>"]
  end
  subgraph c_7_v3_direct_request_key_hooks_m_v3_scripts["v3/scripts"]
    c_7_v3_direct_request_key_hooks_7["v3/scripts<br/>main<br/><small>v3/scripts/install-cli.mjs</small>"]
    c_7_v3_direct_request_key_hooks_8["v3/scripts<br/>copyExecutableAtomic<br/><small>v3/scripts/install-cli.mjs</small>"]
    c_7_v3_direct_request_key_hooks_9["v3/scripts<br/>installAliasAtomic<br/><small>v3/scripts/install-cli.mjs</small>"]
  end
  c_7_v3_direct_request_key_hooks_0 -->|v3-direct-request-key-01<br/>V3ResponsesDirect11Policy → V3Provider12ResponsesWirePayload| c_7_v3_direct_request_key_hooks_1
  c_7_v3_direct_request_key_hooks_2 -->|v3-direct-request-key-03<br/>V3ResponsesDirect11Policy → V3Provider12ResponsesWirePayload| c_7_v3_direct_request_key_hooks_3
  c_7_v3_direct_request_key_hooks_4 -->|v3-direct-request-key-02<br/>V3ChatDirect11Policy → V3Provider12ResponsesWirePayload| c_7_v3_direct_request_key_hooks_1
  c_7_v3_direct_request_key_hooks_5 -->|v3-direct-request-key-04<br/>V3ChatDirect11Policy → V3Provider12ResponsesWirePayload| c_7_v3_direct_request_key_hooks_6
  c_7_v3_direct_request_key_hooks_7 -->|v3-install-02<br/>V3Install02RustBinaryBuilt → V3Install03DirectBinaryPublished| c_7_v3_direct_request_key_hooks_8
  c_7_v3_direct_request_key_hooks_7 -->|v3-install-03<br/>V3Install03DirectBinaryPublished → V3Install04CommandAliasesPublished| c_7_v3_direct_request_key_hooks_9
```

| Step | Node edge | Status | Caller | Callee | Owner |
| --- | --- | --- | --- | --- | --- |
| `v3-direct-request-key-01` | `V3ResponsesDirect11Policy` → `V3Provider12ResponsesWirePayload` | anchored | responses_direct_request_projection_hook<br/><small>routecodex-v3-runtime/src/hooks.rs</small> | apply_v3_direct_request_key_hook<br/><small>routecodex-v3-runtime/src/kernel/direct_request_key_hooks.rs</small> | `v3.direct.request_key_hooks` |
| `v3-direct-request-key-03` | `V3ResponsesDirect11Policy` → `V3Provider12ResponsesWirePayload` | anchored | responses_direct_request_projection_hook_with_key_catalog<br/><small>routecodex-v3-runtime/src/hooks.rs</small> | apply_v3_direct_request_key_hook_with_catalog<br/><small>routecodex-v3-runtime/src/hooks.rs</small> | `v3.direct.request_key_hooks` |
| `v3-direct-request-key-02` | `V3ChatDirect11Policy` → `V3Provider12ResponsesWirePayload` | anchored | chat_direct_request_projection_hook<br/><small>routecodex-v3-runtime/src/hooks.rs</small> | apply_v3_direct_request_key_hook<br/><small>routecodex-v3-runtime/src/kernel/direct_request_key_hooks.rs</small> | `v3.direct.request_key_hooks` |
| `v3-direct-request-key-04` | `V3ChatDirect11Policy` → `V3Provider12ResponsesWirePayload` | anchored | execute_v3_direct_runtime_kernel_core_with_key_catalog<br/><small>routecodex-v3-runtime/src/kernel/v3_direct_core.rs</small> | V3DirectOutboundHooks::run<br/><small>routecodex-v3-runtime/src/operation_runner/provider_request.rs</small> | `v3.direct.request_key_hooks` |
| `v3-install-02` | `V3Install02RustBinaryBuilt` → `V3Install03DirectBinaryPublished` | anchored | main<br/><small>v3/scripts/install-cli.mjs</small> | copyExecutableAtomic<br/><small>v3/scripts/install-cli.mjs</small> | `v3.global_binary_install` |
| `v3-install-03` | `V3Install03DirectBinaryPublished` → `V3Install04CommandAliasesPublished` | anchored | main<br/><small>v3/scripts/install-cli.mjs</small> | installAliasAtomic<br/><small>v3/scripts/install-cli.mjs</small> | `v3.global_binary_install` |

## v3.provider_compat_profile.request

The request provider-compat node consumes the adjacent provider-semantic payload plus the selected target capability and provider-policy carrier, validates the normal-payload boundary, applies the selected provider-family wire profile, projects the provider-declared output cap, applies the provider-configurable reasoning-effort override, and preserves representable images and paired tool receipts across the complete forwarded history independently of target capability metadata.

Owner feature: `v3.provider_compat_profile_loading`

```mermaid
flowchart TD
  subgraph c_8_v3_provider_compat_profile_request_m_provider_compat_core["provider-compat-core"]
    c_8_v3_provider_compat_profile_request_1["provider-compat-core<br/>run_req_outbound_stage3_compat<br/><small>provider-compat-core/src/lib.rs</small>"]
  end
  subgraph c_8_v3_provider_compat_profile_request_m_v3_runtime__hub_v1["v3-runtime::hub_v1"]
    c_8_v3_provider_compat_profile_request_0["v3-runtime::hub_v1<br/>apply_v3_provider_req_compat_to_provider_payload<br/><small>routecodex-v3-runtime/src/hub_v1/provider_req_compat_06_provider_compat.rs</small>"]
  end
  c_8_v3_provider_compat_profile_request_0 -->|v3-provider-compat-profile-request-01<br/>V3HubReqOutbound07ProviderSemantic → ProviderReqCompat06ProviderCompat| c_8_v3_provider_compat_profile_request_1
```

| Step | Node edge | Status | Caller | Callee | Owner |
| --- | --- | --- | --- | --- | --- |
| `v3-provider-compat-profile-request-01` | `V3HubReqOutbound07ProviderSemantic` → `ProviderReqCompat06ProviderCompat` | anchored | apply_v3_provider_req_compat_to_provider_payload<br/><small>routecodex-v3-runtime/src/hub_v1/provider_req_compat_06_provider_compat.rs</small> | run_req_outbound_stage3_compat<br/><small>provider-compat-core/src/lib.rs</small> | `v3.provider_compat_profile_loading` |

## v3.provider_compat.zen_health_probe

The selected Zen private profile shapes inert streaming recovery probes before Provider transport; Runtime uses its existing semantic SSE decoder for recovery.

Owner feature: `v3.provider_global_subscription_probe`

```mermaid
flowchart TD
  subgraph c_9_v3_provider_compat_zen_health_probe_m_provider_compat_core["provider-compat-core"]
    c_9_v3_provider_compat_zen_health_probe_1["provider-compat-core<br/>apply_opencode_zen_probe_request<br/><small>provider-compat-core/src/opencode_zen_tcm.rs</small>"]
  end
  subgraph c_9_v3_provider_compat_zen_health_probe_m_v3_provider_responses["v3-provider-responses"]
    c_9_v3_provider_compat_zen_health_probe_0["v3-provider-responses<br/>build_v3_provider_global_probe_request<br/><small>routecodex-v3-provider-responses/src/probe.rs</small>"]
  end
  c_9_v3_provider_compat_zen_health_probe_0 -->|v3-zen-health-probe-compat<br/>ProviderProbeRequest → ProviderPrivateProbeCompat| c_9_v3_provider_compat_zen_health_probe_1
```

| Step | Node edge | Status | Caller | Callee | Owner |
| --- | --- | --- | --- | --- | --- |
| `v3-zen-health-probe-compat` | `ProviderProbeRequest` → `ProviderPrivateProbeCompat` | anchored | build_v3_provider_global_probe_request<br/><small>routecodex-v3-provider-responses/src/probe.rs</small> | apply_opencode_zen_probe_request<br/><small>provider-compat-core/src/opencode_zen_tcm.rs</small> | `v3.provider_global_subscription_probe` |

## v3.provider_compat.request_invalid_error_source

Request-shape compatibility failures enter the canonical typed Error01 source chain before relay policy and client projection.

Owner feature: `v3.provider_compat_profile_loading`

```mermaid
flowchart TD
  subgraph c_10_v3_provider_compat_request_invalid_error_source_m_v3_runtime__hub_v1["v3-runtime::hub_v1"]
    c_10_v3_provider_compat_request_invalid_error_source_0["v3-runtime::hub_v1<br/>provider_request_relay_failure<br/><small>routecodex-v3-runtime/src/hub_v1/responses_relay_failures.rs</small>"]
    c_10_v3_provider_compat_request_invalid_error_source_1["v3-runtime::hub_v1<br/>provider_request_payload_source<br/><small>routecodex-v3-runtime/src/hub_v1/provider_compat_error.rs</small>"]
  end
  c_10_v3_provider_compat_request_invalid_error_source_0 -->|v3-provider-compat-profile-request-invalid-source-01<br/>ProviderReqCompat06ProviderCompat → V3Error01SourceRaised| c_10_v3_provider_compat_request_invalid_error_source_1
```

| Step | Node edge | Status | Caller | Callee | Owner |
| --- | --- | --- | --- | --- | --- |
| `v3-provider-compat-profile-request-invalid-source-01` | `ProviderReqCompat06ProviderCompat` → `V3Error01SourceRaised` | anchored | provider_request_relay_failure<br/><small>routecodex-v3-runtime/src/hub_v1/responses_relay_failures.rs</small> | provider_request_payload_source<br/><small>routecodex-v3-runtime/src/hub_v1/provider_compat_error.rs</small> | `v3.provider_compat_profile_loading` |

## v3.provider_compat_profile.response

The response provider-compat node consumes only the adjacent provider-raw payload, validates the normal-payload boundary, and applies the selected provider-family response profile before Hub response normalization.

Owner feature: `v3.provider_compat_profile_loading`

```mermaid
flowchart TD
  subgraph c_11_v3_provider_compat_profile_response_m_provider_compat_core["provider-compat-core"]
    c_11_v3_provider_compat_profile_response_1["provider-compat-core<br/>run_resp_inbound_stage3_compat<br/><small>provider-compat-core/src/lib.rs</small>"]
  end
  subgraph c_11_v3_provider_compat_profile_response_m_v3_runtime__hub_v1["v3-runtime::hub_v1"]
    c_11_v3_provider_compat_profile_response_0["v3-runtime::hub_v1<br/>apply_v3_provider_resp_compat<br/><small>routecodex-v3-runtime/src/hub_v1/provider_resp_compat_02_provider_compat.rs</small>"]
  end
  c_11_v3_provider_compat_profile_response_0 -->|v3-provider-compat-profile-response-01<br/>V3ProviderRespInbound01Raw → ProviderRespCompat02ProviderCompat| c_11_v3_provider_compat_profile_response_1
```

| Step | Node edge | Status | Caller | Callee | Owner |
| --- | --- | --- | --- | --- | --- |
| `v3-provider-compat-profile-response-01` | `V3ProviderRespInbound01Raw` → `ProviderRespCompat02ProviderCompat` | anchored | apply_v3_provider_resp_compat<br/><small>routecodex-v3-runtime/src/hub_v1/provider_resp_compat_02_provider_compat.rs</small> | run_resp_inbound_stage3_compat<br/><small>provider-compat-core/src/lib.rs</small> | `v3.provider_compat_profile_loading` |

## v3.opencode_zen_tcm.request

Explicit provider Compat binds the real TCM executor, appends executable native aliases, and restores canonical native history with actual paired results.

Owner feature: `v3.provider_compat_profile_loading`

```mermaid
flowchart TD
  subgraph c_12_v3_opencode_zen_tcm_request_m_provider_compat_core["provider-compat-core"]
    c_12_v3_opencode_zen_tcm_request_1["provider-compat-core<br/>compile_opencode_zen_tcm_bridge<br/><small>provider-compat-core/src/opencode_zen_tcm.rs</small>"]
    c_12_v3_opencode_zen_tcm_request_2["provider-compat-core<br/>apply_opencode_zen_tcm_request<br/><small>provider-compat-core/src/opencode_zen_tcm.rs</small>"]
  end
  subgraph c_12_v3_opencode_zen_tcm_request_m_v3_runtime__hub_v1["v3-runtime::hub_v1"]
    c_12_v3_opencode_zen_tcm_request_0["v3-runtime::hub_v1<br/>build_provider_req_compat_06_from_v3_hub_req_outbound_07<br/><small>routecodex-v3-runtime/src/hub_v1/provider_req_compat_06_provider_compat.rs</small>"]
  end
  c_12_v3_opencode_zen_tcm_request_0 -->|v3-zen-tcm-request-01<br/>V3HubReqOutbound07ProviderSemantic → ProviderReqCompat06ProviderCompat| c_12_v3_opencode_zen_tcm_request_1
  c_12_v3_opencode_zen_tcm_request_0 -->|v3-zen-tcm-request-02<br/>ProviderReqCompat06ProviderCompat → V3ProviderReqOutbound08WirePayload| c_12_v3_opencode_zen_tcm_request_2
```

| Step | Node edge | Status | Caller | Callee | Owner |
| --- | --- | --- | --- | --- | --- |
| `v3-zen-tcm-request-01` | `V3HubReqOutbound07ProviderSemantic` → `ProviderReqCompat06ProviderCompat` | anchored | build_provider_req_compat_06_from_v3_hub_req_outbound_07<br/><small>routecodex-v3-runtime/src/hub_v1/provider_req_compat_06_provider_compat.rs</small> | compile_opencode_zen_tcm_bridge<br/><small>provider-compat-core/src/opencode_zen_tcm.rs</small> | `v3.provider_compat_profile_loading` |
| `v3-zen-tcm-request-02` | `ProviderReqCompat06ProviderCompat` → `V3ProviderReqOutbound08WirePayload` | anchored | build_provider_req_compat_06_from_v3_hub_req_outbound_07<br/><small>routecodex-v3-runtime/src/hub_v1/provider_req_compat_06_provider_compat.rs</small> | apply_opencode_zen_tcm_request<br/><small>provider-compat-core/src/opencode_zen_tcm.rs</small> | `v3.provider_compat_profile_loading` |

## v3.opencode_zen_tcm.response

Response Compat consumes the exact attempt binding, converts only appended aliases into the real executor, then existing standard projection restores custom namespace identity.

Owner feature: `v3.provider_compat_profile_loading`

```mermaid
flowchart TD
  subgraph c_13_v3_opencode_zen_tcm_response_m_provider_compat_core["provider-compat-core"]
    c_13_v3_opencode_zen_tcm_response_1["provider-compat-core<br/>apply_opencode_zen_tcm_response<br/><small>provider-compat-core/src/opencode_zen_tcm.rs</small>"]
  end
  subgraph c_13_v3_opencode_zen_tcm_response_m_v3_runtime__hub_v1["v3-runtime::hub_v1"]
    c_13_v3_opencode_zen_tcm_response_0["v3-runtime::hub_v1<br/>apply_v3_provider_resp_compat<br/><small>routecodex-v3-runtime/src/hub_v1/provider_resp_compat_02_provider_compat.rs</small>"]
  end
  c_13_v3_opencode_zen_tcm_response_0 -->|v3-zen-tcm-response-01<br/>V3ProviderRespInbound01Raw → ProviderRespCompat02ProviderCompat| c_13_v3_opencode_zen_tcm_response_1
```

| Step | Node edge | Status | Caller | Callee | Owner |
| --- | --- | --- | --- | --- | --- |
| `v3-zen-tcm-response-01` | `V3ProviderRespInbound01Raw` → `ProviderRespCompat02ProviderCompat` | anchored | apply_v3_provider_resp_compat<br/><small>routecodex-v3-runtime/src/hub_v1/provider_resp_compat_02_provider_compat.rs</small> | apply_opencode_zen_tcm_response<br/><small>provider-compat-core/src/opencode_zen_tcm.rs</small> | `v3.provider_compat_profile_loading` |

## v3.target.session_global_selection

Target09 candidate sets become Target10 concrete providers through one session-first selection owner shared by Direct planning, Direct pre-send revalidation, initial Relay resolution, and Relay failure reselection.

Owner feature: `v3.virtual_router_target_interpreter`

```mermaid
flowchart TD
  subgraph c_14_v3_target_session_global_selection_m_v3_runtime["v3-runtime"]
    c_14_v3_target_session_global_selection_3["v3-runtime<br/>plan_v3_responses_protocol_execution_with_recovery<br/><small>routecodex-v3-runtime/src/kernel/direct_protocol_plan.rs</small>"]
    c_14_v3_target_session_global_selection_4["v3-runtime<br/>plan_v3_responses_protocol_execution_with_captured_target<br/><small>routecodex-v3-runtime/src/kernel/direct_protocol_plan.rs</small>"]
    c_14_v3_target_session_global_selection_5["v3-runtime<br/>select_v3_target_with_session_then_global<br/><small>routecodex-v3-runtime/src/provider_failure_runtime_policy.rs</small>"]
    c_14_v3_target_session_global_selection_6["v3-runtime<br/>run_v3_direct_provider_failure_policy_inner<br/><small>routecodex-v3-runtime/src/kernel/direct_runtime_helpers.rs</small>"]
    c_14_v3_target_session_global_selection_7["v3-runtime<br/>execute_v3_direct_runtime_kernel_core<br/><small>routecodex-v3-runtime/src/kernel/v3_direct_core.rs</small>"]
    c_14_v3_target_session_global_selection_8["v3-runtime<br/>resolve_v3_relay_target_outcome<br/><small>routecodex-v3-runtime/src/provider_failure_runtime_policy.rs</small>"]
    c_14_v3_target_session_global_selection_9["v3-runtime<br/>reselect_from_captured_target_plan<br/><small>routecodex-v3-runtime/src/provider_failure_runtime_policy.rs</small>"]
  end
  subgraph c_14_v3_target_session_global_selection_m_v3_server["v3-server"]
    c_14_v3_target_session_global_selection_2["v3-server<br/>pending_endpoint_after_json_parse_inner<br/><small>routecodex-v3-server/src/endpoint_handlers.rs</small>"]
  end
  subgraph c_14_v3_target_session_global_selection_m_v3_target["v3-target"]
    c_14_v3_target_session_global_selection_0["v3-target<br/>V3TargetInterpreter::select_available_with_health_active<br/><small>routecodex-v3-target/src/lib.rs</small>"]
    c_14_v3_target_session_global_selection_1["v3-target<br/>V3ActiveKeySelectionState::choose<br/><small>routecodex-v3-target/src/active_keys.rs</small>"]
  end
  c_14_v3_target_session_global_selection_0 -->|v3-target-active-key-core<br/>V3Target09CandidateSetExpanded → V3Target10ConcreteProviderSelected| c_14_v3_target_session_global_selection_1
  c_14_v3_target_session_global_selection_2 -->|v3-rd-target-select-live-recovery<br/>V3Server03HttpRequestRaw → V3Target10ConcreteProviderSelected| c_14_v3_target_session_global_selection_3
  c_14_v3_target_session_global_selection_4 -->|v3-rd-target-select-direct-plan<br/>V3Target09CandidateSetExpanded → V3Target10ConcreteProviderSelected| c_14_v3_target_session_global_selection_5
  c_14_v3_target_session_global_selection_6 -->|v3-rd-target-select-rate-limit-alternative<br/>V3Target09CandidateSetExpanded → V3Target10ConcreteProviderSelected| c_14_v3_target_session_global_selection_5
  c_14_v3_target_session_global_selection_7 -->|v3-rd-target-select-direct-kernel<br/>V3Target09CandidateSetExpanded → V3Target10ConcreteProviderSelected| c_14_v3_target_session_global_selection_5
  c_14_v3_target_session_global_selection_8 -->|v3-rd-target-select-relay-initial<br/>V3Target09CandidateSetExpanded → V3Target10ConcreteProviderSelected| c_14_v3_target_session_global_selection_5
  c_14_v3_target_session_global_selection_9 -->|v3-rd-target-select-relay-reselection<br/>V3Target09CandidateSetExpanded → V3Target10ConcreteProviderSelected| c_14_v3_target_session_global_selection_5
```

| Step | Node edge | Status | Caller | Callee | Owner |
| --- | --- | --- | --- | --- | --- |
| `v3-target-active-key-core` | `V3Target09CandidateSetExpanded` → `V3Target10ConcreteProviderSelected` | anchored | V3TargetInterpreter::select_available_with_health_active<br/><small>routecodex-v3-target/src/lib.rs</small> | V3ActiveKeySelectionState::choose<br/><small>routecodex-v3-target/src/active_keys.rs</small> | `v3.virtual_router_target_interpreter` |
| `v3-rd-target-select-live-recovery` | `V3Server03HttpRequestRaw` → `V3Target10ConcreteProviderSelected` | anchored | pending_endpoint_after_json_parse_inner<br/><small>routecodex-v3-server/src/endpoint_handlers.rs</small> | plan_v3_responses_protocol_execution_with_recovery<br/><small>routecodex-v3-runtime/src/kernel/direct_protocol_plan.rs</small> | `v3.virtual_router_target_interpreter` |
| `v3-rd-target-select-direct-plan` | `V3Target09CandidateSetExpanded` → `V3Target10ConcreteProviderSelected` | anchored | plan_v3_responses_protocol_execution_with_captured_target<br/><small>routecodex-v3-runtime/src/kernel/direct_protocol_plan.rs</small> | select_v3_target_with_session_then_global<br/><small>routecodex-v3-runtime/src/provider_failure_runtime_policy.rs</small> | `v3.virtual_router_target_interpreter` |
| `v3-rd-target-select-rate-limit-alternative` | `V3Target09CandidateSetExpanded` → `V3Target10ConcreteProviderSelected` | anchored | run_v3_direct_provider_failure_policy_inner<br/><small>routecodex-v3-runtime/src/kernel/direct_runtime_helpers.rs</small> | select_v3_target_with_session_then_global<br/><small>routecodex-v3-runtime/src/provider_failure_runtime_policy.rs</small> | `v3.virtual_router_target_interpreter` |
| `v3-rd-target-select-direct-kernel` | `V3Target09CandidateSetExpanded` → `V3Target10ConcreteProviderSelected` | anchored | execute_v3_direct_runtime_kernel_core<br/><small>routecodex-v3-runtime/src/kernel/v3_direct_core.rs</small> | select_v3_target_with_session_then_global<br/><small>routecodex-v3-runtime/src/provider_failure_runtime_policy.rs</small> | `v3.virtual_router_target_interpreter` |
| `v3-rd-target-select-relay-initial` | `V3Target09CandidateSetExpanded` → `V3Target10ConcreteProviderSelected` | anchored | resolve_v3_relay_target_outcome<br/><small>routecodex-v3-runtime/src/provider_failure_runtime_policy.rs</small> | select_v3_target_with_session_then_global<br/><small>routecodex-v3-runtime/src/provider_failure_runtime_policy.rs</small> | `v3.virtual_router_target_interpreter` |
| `v3-rd-target-select-relay-reselection` | `V3Target09CandidateSetExpanded` → `V3Target10ConcreteProviderSelected` | anchored | reselect_from_captured_target_plan<br/><small>routecodex-v3-runtime/src/provider_failure_runtime_policy.rs</small> | select_v3_target_with_session_then_global<br/><small>routecodex-v3-runtime/src/provider_failure_runtime_policy.rs</small> | `v3.virtual_router_target_interpreter` |

## v3.codex_sample_retention_snap_scope

Debug-bounded request and response copies move from explicit manifest authorization through a single V3CodexSampleStore-owned queue and worker to the filesystem without entering MetadataCenter or normal payload truth. The queue bounds pending and in-flight writes to 64 MiB, charging each job's serialized payload plus a fixed per-job overhead so a full-sampling burst is not dropped by a message-count limit while total queued memory stays bounded. Overload is failure-ledger reported without rejecting business requests. Barriers wait for previously accepted writes and report a non-destructive failure snapshot; worker shutdown drains the bounded ledger, including any omitted-count summary, for aggregate lifecycle reporting. Server startup starts the worker after fallible listener preparation and before listener tasks begin accepting requests. Diagnostic payloads remain verbatim, dev builds sample by default, error evidence force-writes, ordinary successes retain a global budget of at most 100 request directories across all endpoints and ports, and failed attempts use a separate 256-directory in-floor reserve.

Owner feature: `v3.codex_sample_retention_snap_scope`

```mermaid
flowchart TD
  subgraph c_15_v3_codex_sample_retention_snap_scope_m_v3_debug["v3-debug"]
    c_15_v3_codex_sample_retention_snap_scope_1["v3-debug<br/>V3DebugRuntime::project_payload_verbatim<br/><small>routecodex-v3-debug/src/lib.rs</small>"]
    c_15_v3_codex_sample_retention_snap_scope_2["v3-debug<br/>V3CodexSampleStore::enqueue_persist<br/><small>routecodex-v3-debug/src/sample_store.rs</small>"]
    c_15_v3_codex_sample_retention_snap_scope_4["v3-debug<br/>run_v3_codex_sample_persist_worker<br/><small>routecodex-v3-debug/src/sample_store.rs</small>"]
    c_15_v3_codex_sample_retention_snap_scope_5["v3-debug<br/>persist_v3_codex_sample_persist_job<br/><small>routecodex-v3-debug/src/sample_store.rs</small>"]
    c_15_v3_codex_sample_retention_snap_scope_6["v3-debug<br/>V3CodexSampleStore::persist<br/><small>routecodex-v3-debug/src/sample_store.rs</small>"]
    c_15_v3_codex_sample_retention_snap_scope_7["v3-debug<br/>record_v3_codex_sample_persist_failure<br/><small>routecodex-v3-debug/src/sample_store.rs</small>"]
    c_15_v3_codex_sample_retention_snap_scope_8["v3-debug<br/>V3CodexSamplePersistHandle::shutdown<br/><small>routecodex-v3-debug/src/sample_store.rs</small>"]
    c_15_v3_codex_sample_retention_snap_scope_9["v3-debug<br/>V3CodexSampleStore::persist_failures<br/><small>routecodex-v3-debug/src/sample_store.rs</small>"]
  end
  subgraph c_15_v3_codex_sample_retention_snap_scope_m_v3_server["v3-server"]
    c_15_v3_codex_sample_retention_snap_scope_0["v3-server<br/>capture_v3_live_raw_request<br/><small>routecodex-v3-server/src/live_snapshot.rs</small>"]
    c_15_v3_codex_sample_retention_snap_scope_3["v3-server<br/>capture_v3_responses_direct_provider_snapshots<br/><small>routecodex-v3-server/src/live_snapshot.rs</small>"]
    c_15_v3_codex_sample_retention_snap_scope_10["v3-server<br/>V3ServerAggregateHandle::shutdown<br/><small>routecodex-v3-server/src/lib.rs</small>"]
    c_15_v3_codex_sample_retention_snap_scope_11["v3-server<br/>V3ServerAggregateHandle::prepare_for_exec<br/><small>routecodex-v3-server/src/lib.rs</small>"]
  end
  c_15_v3_codex_sample_retention_snap_scope_0 -->|v3-codex-sample-01<br/>V3CodexSample02ManifestAuthorizationPublished → V3DebugPayloadBudgetApplied| c_15_v3_codex_sample_retention_snap_scope_1
  c_15_v3_codex_sample_retention_snap_scope_0 -->|v3-codex-sample-02<br/>V3DebugPayloadBudgetApplied → V3CodexSamplePersistJobQueued| c_15_v3_codex_sample_retention_snap_scope_2
  c_15_v3_codex_sample_retention_snap_scope_3 -->|v3-codex-sample-03<br/>V3ProviderResp14Raw → V3CodexSamplePersistJobQueued| c_15_v3_codex_sample_retention_snap_scope_2
  c_15_v3_codex_sample_retention_snap_scope_4 -->|v3-codex-sample-04<br/>V3CodexSamplePersistJobQueued → V3CodexSamplePersistJobDispatched| c_15_v3_codex_sample_retention_snap_scope_5
  c_15_v3_codex_sample_retention_snap_scope_5 -->|v3-codex-sample-05<br/>V3CodexSamplePersistJobDispatched → V3CodexSample06RetentionEnforced| c_15_v3_codex_sample_retention_snap_scope_6
  c_15_v3_codex_sample_retention_snap_scope_5 -->|v3-codex-sample-06<br/>V3CodexSamplePersistJobFailed → V3CodexSamplePersistFailureReported| c_15_v3_codex_sample_retention_snap_scope_7
  c_15_v3_codex_sample_retention_snap_scope_8 -->|v3-codex-sample-07<br/>V3CodexSamplePersistFailureReported → V3CodexSamplePersistFailureDrained| c_15_v3_codex_sample_retention_snap_scope_9
  c_15_v3_codex_sample_retention_snap_scope_10 -->|v3-codex-sample-08<br/>V3CodexSamplePersistFailureDrained → V3CodexSamplePersistFailureReturned| c_15_v3_codex_sample_retention_snap_scope_8
  c_15_v3_codex_sample_retention_snap_scope_11 -->|v3-codex-sample-09<br/>V3CodexSamplePersistFailureDrained → V3CodexSamplePersistFailureReturned| c_15_v3_codex_sample_retention_snap_scope_8
```

| Step | Node edge | Status | Caller | Callee | Owner |
| --- | --- | --- | --- | --- | --- |
| `v3-codex-sample-01` | `V3CodexSample02ManifestAuthorizationPublished` → `V3DebugPayloadBudgetApplied` | anchored | capture_v3_live_raw_request<br/><small>routecodex-v3-server/src/live_snapshot.rs</small> | V3DebugRuntime::project_payload_verbatim<br/><small>routecodex-v3-debug/src/lib.rs</small> | `v3.codex_sample_retention_snap_scope` |
| `v3-codex-sample-02` | `V3DebugPayloadBudgetApplied` → `V3CodexSamplePersistJobQueued` | anchored | capture_v3_live_raw_request<br/><small>routecodex-v3-server/src/live_snapshot.rs</small> | V3CodexSampleStore::enqueue_persist<br/><small>routecodex-v3-debug/src/sample_store.rs</small> | `v3.codex_sample_retention_snap_scope` |
| `v3-codex-sample-03` | `V3ProviderResp14Raw` → `V3CodexSamplePersistJobQueued` | anchored | capture_v3_responses_direct_provider_snapshots<br/><small>routecodex-v3-server/src/live_snapshot.rs</small> | V3CodexSampleStore::enqueue_persist<br/><small>routecodex-v3-debug/src/sample_store.rs</small> | `v3.codex_sample_retention_snap_scope` |
| `v3-codex-sample-04` | `V3CodexSamplePersistJobQueued` → `V3CodexSamplePersistJobDispatched` | anchored | run_v3_codex_sample_persist_worker<br/><small>routecodex-v3-debug/src/sample_store.rs</small> | persist_v3_codex_sample_persist_job<br/><small>routecodex-v3-debug/src/sample_store.rs</small> | `v3.codex_sample_retention_snap_scope` |
| `v3-codex-sample-05` | `V3CodexSamplePersistJobDispatched` → `V3CodexSample06RetentionEnforced` | anchored | persist_v3_codex_sample_persist_job<br/><small>routecodex-v3-debug/src/sample_store.rs</small> | V3CodexSampleStore::persist<br/><small>routecodex-v3-debug/src/sample_store.rs</small> | `v3.codex_sample_retention_snap_scope` |
| `v3-codex-sample-06` | `V3CodexSamplePersistJobFailed` → `V3CodexSamplePersistFailureReported` | anchored | persist_v3_codex_sample_persist_job<br/><small>routecodex-v3-debug/src/sample_store.rs</small> | record_v3_codex_sample_persist_failure<br/><small>routecodex-v3-debug/src/sample_store.rs</small> | `v3.codex_sample_retention_snap_scope` |
| `v3-codex-sample-07` | `V3CodexSamplePersistFailureReported` → `V3CodexSamplePersistFailureDrained` | anchored | V3CodexSamplePersistHandle::shutdown<br/><small>routecodex-v3-debug/src/sample_store.rs</small> | V3CodexSampleStore::persist_failures<br/><small>routecodex-v3-debug/src/sample_store.rs</small> | `v3.codex_sample_retention_snap_scope` |
| `v3-codex-sample-08` | `V3CodexSamplePersistFailureDrained` → `V3CodexSamplePersistFailureReturned` | anchored | V3ServerAggregateHandle::shutdown<br/><small>routecodex-v3-server/src/lib.rs</small> | V3CodexSamplePersistHandle::shutdown<br/><small>routecodex-v3-debug/src/sample_store.rs</small> | `v3.codex_sample_retention_snap_scope` |
| `v3-codex-sample-09` | `V3CodexSamplePersistFailureDrained` → `V3CodexSamplePersistFailureReturned` | anchored | V3ServerAggregateHandle::prepare_for_exec<br/><small>routecodex-v3-server/src/lib.rs</small> | V3CodexSamplePersistHandle::shutdown<br/><small>routecodex-v3-debug/src/sample_store.rs</small> | `v3.codex_sample_retention_snap_scope` |

## v3.managed_restart_attempt

Lifecycle retains the original aggregate and hooks owner until native exec succeeds; current and previous-release transfer protocols converge on one exact adoption finish.

Owner feature: `v3.managed_server_lifecycle`

```mermaid
flowchart TD
  subgraph c_16_v3_managed_restart_attempt_m_v3_debug["v3-debug"]
    c_16_v3_managed_restart_attempt_35["v3-debug<br/>V3CodexSamplePersistHandle::quiesce_for_exec<br/><small>routecodex-v3-debug/src/sample_store.rs</small>"]
    c_16_v3_managed_restart_attempt_36["v3-debug<br/>V3CodexSamplePersistHandle::wait_for_drain<br/><small>routecodex-v3-debug/src/sample_store.rs</small>"]
  end
  subgraph c_16_v3_managed_restart_attempt_m_v3_lifecycle["v3-lifecycle"]
    c_16_v3_managed_restart_attempt_0["v3-lifecycle<br/>prepare_previous_release_restart_transfer<br/><small>routecodex-v3-lifecycle/src/exec_restart.rs</small>"]
    c_16_v3_managed_restart_attempt_1["v3-lifecycle<br/>V3HooksSidecarSupervisor::ensure_exec_target_available<br/><small>routecodex-v3-lifecycle/src/hooks_sidecar.rs</small>"]
    c_16_v3_managed_restart_attempt_2["v3-lifecycle<br/>restart_managed_runtime_in_place<br/><small>routecodex-v3-lifecycle/src/control_plane.rs</small>"]
    c_16_v3_managed_restart_attempt_3["v3-lifecycle<br/>V3ManagedLifecycle::restart_with_observer<br/><small>routecodex-v3-lifecycle/src/lib.rs</small>"]
    c_16_v3_managed_restart_attempt_4["v3-lifecycle<br/>bind_previous_release_restart_transfer<br/><small>routecodex-v3-lifecycle/src/exec_restart.rs</small>"]
    c_16_v3_managed_restart_attempt_7["v3-lifecycle<br/>V3ManagedLifecycle::run_managed_child_with_declaration<br/><small>routecodex-v3-lifecycle/src/lib.rs</small>"]
    c_16_v3_managed_restart_attempt_8["v3-lifecycle<br/>V3HooksSidecarSupervisor::cleanup_exec_owner<br/><small>routecodex-v3-lifecycle/src/hooks_sidecar.rs</small>"]
    c_16_v3_managed_restart_attempt_9["v3-lifecycle<br/>send_restart_control<br/><small>routecodex-v3-lifecycle/src/control_plane.rs</small>"]
    c_16_v3_managed_restart_attempt_10["v3-lifecycle<br/>send_control_without_timeout<br/><small>routecodex-v3-lifecycle/src/control_plane.rs</small>"]
    c_16_v3_managed_restart_attempt_11["v3-lifecycle<br/>adopt_exec_restart_declaration_change<br/><small>routecodex-v3-lifecycle/src/exec_restart.rs</small>"]
    c_16_v3_managed_restart_attempt_12["v3-lifecycle<br/>V3HooksSidecarSupervisor::retain_exec_owner<br/><small>routecodex-v3-lifecycle/src/hooks_sidecar.rs</small>"]
    c_16_v3_managed_restart_attempt_13["v3-lifecycle<br/>pending_hooks_cleanup_directory<br/><small>routecodex-v3-lifecycle/src/hooks_sidecar.rs</small>"]
    c_16_v3_managed_restart_attempt_14["v3-lifecycle<br/>start_managed_hooks_sidecar_cancelable<br/><small>routecodex-v3-lifecycle/src/hooks_sidecar.rs</small>"]
    c_16_v3_managed_restart_attempt_15["v3-lifecycle<br/>start_configured_hooks_sidecar_with_timeout_and_cancel<br/><small>routecodex-v3-lifecycle/src/hooks_sidecar.rs</small>"]
    c_16_v3_managed_restart_attempt_16["v3-lifecycle<br/>control_restart_plan<br/><small>routecodex-v3-lifecycle/src/restart_plan.rs</small>"]
    c_16_v3_managed_restart_attempt_17["v3-lifecycle<br/>V3ManagedLifecycle::declaration<br/><small>routecodex-v3-lifecycle/src/lib.rs</small>"]
    c_16_v3_managed_restart_attempt_18["v3-lifecycle<br/>V3ManagedLifecycle::declaration_with_runtime<br/><small>routecodex-v3-lifecycle/src/lib.rs</small>"]
    c_16_v3_managed_restart_attempt_20["v3-lifecycle<br/>cleanup_rejected_restart_handoff<br/><small>routecodex-v3-lifecycle/src/control_plane.rs</small>"]
    c_16_v3_managed_restart_attempt_21["v3-lifecycle<br/>adopt_previous_release_restart_declaration_change<br/><small>routecodex-v3-lifecycle/src/exec_restart.rs</small>"]
    c_16_v3_managed_restart_attempt_22["v3-lifecycle<br/>finish_exec_restart_adoption<br/><small>routecodex-v3-lifecycle/src/exec_restart.rs</small>"]
    c_16_v3_managed_restart_attempt_23["v3-lifecycle<br/>shutdown_managed_runtime<br/><small>routecodex-v3-lifecycle/src/control_plane.rs</small>"]
    c_16_v3_managed_restart_attempt_24["v3-lifecycle<br/>settle_terminal_restart_plan<br/><small>routecodex-v3-lifecycle/src/restart_plan.rs</small>"]
    c_16_v3_managed_restart_attempt_25["v3-lifecycle<br/>V3ManagedLifecycle::force_stop_after_graceful_timeout<br/><small>routecodex-v3-lifecycle/src/lib.rs</small>"]
    c_16_v3_managed_restart_attempt_26["v3-lifecycle<br/>forced_stop_custody<br/><small>routecodex-v3-lifecycle/src/lib.rs</small>"]
    c_16_v3_managed_restart_attempt_27["v3-lifecycle<br/>cleanup_forced_stopped_runtime_state<br/><small>routecodex-v3-lifecycle/src/lib.rs</small>"]
    c_16_v3_managed_restart_attempt_28["v3-lifecycle<br/>remove_verified_generation_plan<br/><small>routecodex-v3-lifecycle/src/restart_plan.rs</small>"]
    c_16_v3_managed_restart_attempt_29["v3-lifecycle<br/>cleanup_previous_exec_restart_owner<br/><small>routecodex-v3-lifecycle/src/exec_restart.rs</small>"]
    c_16_v3_managed_restart_attempt_30["v3-lifecycle<br/>write_status<br/><small>routecodex-v3-lifecycle/src/fs_locks.rs</small>"]
    c_16_v3_managed_restart_attempt_31["v3-lifecycle<br/>verify_published_declaration<br/><small>routecodex-v3-lifecycle/src/fs_locks.rs</small>"]
    c_16_v3_managed_restart_attempt_32["v3-lifecycle<br/>read_pending_startup_detail<br/><small>routecodex-v3-lifecycle/src/control_plane.rs</small>"]
    c_16_v3_managed_restart_attempt_33["v3-lifecycle<br/>remove_restart_plan_for_previous_control_identity<br/><small>routecodex-v3-lifecycle/src/restart_plan.rs</small>"]
  end
  subgraph c_16_v3_managed_restart_attempt_m_v3_runtime["v3-runtime"]
    c_16_v3_managed_restart_attempt_34["v3-runtime<br/>restore_default_provider_transport_handoff_checkpoints<br/><small>routecodex-v3-runtime/src/kernel/default_transport.rs</small>"]
  end
  subgraph c_16_v3_managed_restart_attempt_m_v3_server["v3-server"]
    c_16_v3_managed_restart_attempt_5["v3-server<br/>V3ServerAggregateHandle::prepare_exec_attempt<br/><small>routecodex-v3-server/src/lib.rs</small>"]
    c_16_v3_managed_restart_attempt_6["v3-server<br/>V3ServerRequestActivityGate::pause_dispatch<br/><small>routecodex-v3-server/src/session_admission.rs</small>"]
    c_16_v3_managed_restart_attempt_19["v3-server<br/>V3FrontTransportBroker::freeze<br/><small>routecodex-v3-server/src/restart_handoff.rs</small>"]
    c_16_v3_managed_restart_attempt_37["v3-server<br/>spawn_v3_server_aggregate_with_admin_and_hooks_sidecar_socket<br/><small>routecodex-v3-server/src/lib.rs</small>"]
    c_16_v3_managed_restart_attempt_38["v3-server<br/>build_v3_server_startup_01_listener_set_from_config_05<br/><small>routecodex-v3-server/src/lib.rs</small>"]
  end
  c_16_v3_managed_restart_attempt_0 -->|v3-restart-cli-check-hooks-target<br/>V3Lifecycle06LiveControlled → V3LifecycleRestartPrepared| c_16_v3_managed_restart_attempt_1
  c_16_v3_managed_restart_attempt_2 -->|v3-restart-handler-check-hooks-target<br/>V3Lifecycle06LiveControlled → V3LifecycleRestartPrepared| c_16_v3_managed_restart_attempt_1
  c_16_v3_managed_restart_attempt_3 -->|v3-restart-prepare-previous-release-transfer<br/>V3Lifecycle06LiveControlled → V3LifecycleRestartPrepared| c_16_v3_managed_restart_attempt_0
  c_16_v3_managed_restart_attempt_2 -->|v3-restart-bind-transfer-rejection-guard<br/>V3Lifecycle06LiveControlled → V3LifecycleRestartPrepared| c_16_v3_managed_restart_attempt_4
  c_16_v3_managed_restart_attempt_2 -->|v3-restart-prepare-live<br/>V3Lifecycle06LiveControlled → V3LifecycleRestartPrepared| c_16_v3_managed_restart_attempt_5
  c_16_v3_managed_restart_attempt_5 -->|v3-restart-quiesce-live<br/>V3LifecycleRestartPrepared → V3Front08ClientTerminalOrError| c_16_v3_managed_restart_attempt_6
  c_16_v3_managed_restart_attempt_7 -->|v3-restart-cleanup-exact-hooks<br/>V3LifecycleRestartExecReentered → V3LifecycleRestartHooksReconciled| c_16_v3_managed_restart_attempt_8
  c_16_v3_managed_restart_attempt_9 -->|v3-restart-control-exchange<br/>V3Lifecycle02InstanceDeclared → V3Lifecycle06LiveControlled| c_16_v3_managed_restart_attempt_10
  c_16_v3_managed_restart_attempt_11 -->|v3-restart-retain-hooks-cleanup-owner<br/>V3LifecycleRestartExecReentered → V3LifecycleRestartHooksOwnerRetained| c_16_v3_managed_restart_attempt_12
  c_16_v3_managed_restart_attempt_8 -->|v3-restart-read-retained-hooks-owner<br/>V3LifecycleRestartHooksOwnerRetained → V3LifecycleRestartHooksOwnerResolved| c_16_v3_managed_restart_attempt_13
  c_16_v3_managed_restart_attempt_14 -->|v3-restart-gate-hooks-replacement<br/>V3LifecycleRestartHooksOwnerResolved → V3LifecycleRestartHooksReconciled| c_16_v3_managed_restart_attempt_15
  c_16_v3_managed_restart_attempt_16 -->|v3-restart-plan-declaration<br/>V3Lifecycle06LiveControlled → V3Lifecycle01ValidatedConfig| c_16_v3_managed_restart_attempt_17
  c_16_v3_managed_restart_attempt_17 -->|v3-restart-declaration-snapshot<br/>V3Lifecycle01ValidatedConfig → V3Lifecycle02InstanceDeclared| c_16_v3_managed_restart_attempt_18
  c_16_v3_managed_restart_attempt_5 -->|v3-restart-freeze-front<br/>V3LifecycleRestartPrepared → V3RuntimeHandoffCheckpoint| c_16_v3_managed_restart_attempt_19
  c_16_v3_managed_restart_attempt_2 -->|v3-restart-cleanup-rejected-artifacts<br/>V3LifecycleRestartPrepared → V3Lifecycle06LiveControlled| c_16_v3_managed_restart_attempt_20
  c_16_v3_managed_restart_attempt_7 -->|v3-restart-adopt-exact-artifacts<br/>V3LifecycleRestartExecReentered → V3Lifecycle05IdentityPublished| c_16_v3_managed_restart_attempt_11
  c_16_v3_managed_restart_attempt_7 -->|v3-restart-adopt-previous-release-transfer<br/>V3LifecycleRestartExecReentered → V3Lifecycle05IdentityPublished| c_16_v3_managed_restart_attempt_21
  c_16_v3_managed_restart_attempt_11 -->|v3-restart-current-shared-adoption-finish<br/>V3LifecycleRestartExecReentered → V3Lifecycle05IdentityPublished| c_16_v3_managed_restart_attempt_22
  c_16_v3_managed_restart_attempt_21 -->|v3-restart-previous-release-shared-adoption-finish<br/>V3LifecycleRestartExecReentered → V3Lifecycle05IdentityPublished| c_16_v3_managed_restart_attempt_22
  c_16_v3_managed_restart_attempt_23 -->|v3-stop-settle-terminal-plan<br/>V3Lifecycle06LiveControlled → V3Lifecycle07GracefullyStopped| c_16_v3_managed_restart_attempt_24
  c_16_v3_managed_restart_attempt_25 -->|v3-forced-stop-verify-custody<br/>V3Lifecycle06LiveControlled → V3Lifecycle07GracefullyStopped| c_16_v3_managed_restart_attempt_26
  c_16_v3_managed_restart_attempt_27 -->|v3-forced-stop-retire-ordinary-plan<br/>V3Lifecycle06LiveControlled → V3Lifecycle07GracefullyStopped| c_16_v3_managed_restart_attempt_28
  c_16_v3_managed_restart_attempt_22 -->|v3-restart-cleanup-previous-owner<br/>V3Lifecycle05IdentityPublished → V3Lifecycle07GracefullyStopped| c_16_v3_managed_restart_attempt_29
  c_16_v3_managed_restart_attempt_29 -->|v3-restart-publish-previous-stopped<br/>V3Lifecycle06LiveControlled → V3Lifecycle07GracefullyStopped| c_16_v3_managed_restart_attempt_30
  c_16_v3_managed_restart_attempt_7 -->|v3-restart-verify-published-declaration<br/>V3LifecycleRestartExecReentered → V3Lifecycle02InstanceDeclared| c_16_v3_managed_restart_attempt_31
  c_16_v3_managed_restart_attempt_7 -->|v3-restart-read-startup-detail<br/>V3LifecycleRestartExecReentered → V3Lifecycle05IdentityPublished| c_16_v3_managed_restart_attempt_32
  c_16_v3_managed_restart_attempt_7 -->|v3-restart-retire-previous-plan<br/>V3LifecycleRestartExecReentered → V3Lifecycle05IdentityPublished| c_16_v3_managed_restart_attempt_33
  c_16_v3_managed_restart_attempt_7 -->|v3-restart-restore-provider-checkpoints<br/>V3LifecycleRestartExecReentered → V3Lifecycle05IdentityPublished| c_16_v3_managed_restart_attempt_34
  c_16_v3_managed_restart_attempt_7 -->|v3-restart-publish-child-status<br/>V3LifecycleRestartExecReentered → V3Lifecycle06LiveControlled| c_16_v3_managed_restart_attempt_30
  c_16_v3_managed_restart_attempt_11 -->|v3-restart-publish-adopted-starting<br/>V3Lifecycle05IdentityPublished → V3Lifecycle04ChildSpawned| c_16_v3_managed_restart_attempt_30
  c_16_v3_managed_restart_attempt_5 -->|v3-restart-wait-sample-persistence<br/>V3LifecycleRestartPrepared → V3CodexSamplePersistFailureReported| c_16_v3_managed_restart_attempt_35
  c_16_v3_managed_restart_attempt_35 -->|v3-restart-drain-quiesced-samples<br/>V3LifecycleRestartPrepared → V3CodexSamplePersistFailureReported| c_16_v3_managed_restart_attempt_36
  c_16_v3_managed_restart_attempt_7 -->|v3-restart-start-aggregate<br/>V3LifecycleRestartExecReentered → V3ServerStartup01ListenerSetPreflight| c_16_v3_managed_restart_attempt_37
  c_16_v3_managed_restart_attempt_37 -->|v3-restart-build-listener-set<br/>V3Config05ManifestPublished → V3ServerStartup01ListenerSetPreflight| c_16_v3_managed_restart_attempt_38
```

| Step | Node edge | Status | Caller | Callee | Owner |
| --- | --- | --- | --- | --- | --- |
| `v3-restart-cli-check-hooks-target` | `V3Lifecycle06LiveControlled` → `V3LifecycleRestartPrepared` | anchored | prepare_previous_release_restart_transfer<br/><small>routecodex-v3-lifecycle/src/exec_restart.rs</small> | V3HooksSidecarSupervisor::ensure_exec_target_available<br/><small>routecodex-v3-lifecycle/src/hooks_sidecar.rs</small> | `v3.managed_server_lifecycle` |
| `v3-restart-handler-check-hooks-target` | `V3Lifecycle06LiveControlled` → `V3LifecycleRestartPrepared` | anchored | restart_managed_runtime_in_place<br/><small>routecodex-v3-lifecycle/src/control_plane.rs</small> | V3HooksSidecarSupervisor::ensure_exec_target_available<br/><small>routecodex-v3-lifecycle/src/hooks_sidecar.rs</small> | `v3.managed_server_lifecycle` |
| `v3-restart-prepare-previous-release-transfer` | `V3Lifecycle06LiveControlled` → `V3LifecycleRestartPrepared` | anchored | V3ManagedLifecycle::restart_with_observer<br/><small>routecodex-v3-lifecycle/src/lib.rs</small> | prepare_previous_release_restart_transfer<br/><small>routecodex-v3-lifecycle/src/exec_restart.rs</small> | `v3.managed_server_lifecycle` |
| `v3-restart-bind-transfer-rejection-guard` | `V3Lifecycle06LiveControlled` → `V3LifecycleRestartPrepared` | anchored | restart_managed_runtime_in_place<br/><small>routecodex-v3-lifecycle/src/control_plane.rs</small> | bind_previous_release_restart_transfer<br/><small>routecodex-v3-lifecycle/src/exec_restart.rs</small> | `v3.managed_server_lifecycle` |
| `v3-restart-prepare-live` | `V3Lifecycle06LiveControlled` → `V3LifecycleRestartPrepared` | anchored | restart_managed_runtime_in_place<br/><small>routecodex-v3-lifecycle/src/control_plane.rs</small> | V3ServerAggregateHandle::prepare_exec_attempt<br/><small>routecodex-v3-server/src/lib.rs</small> | `v3.managed_server_lifecycle` |
| `v3-restart-quiesce-live` | `V3LifecycleRestartPrepared` → `V3Front08ClientTerminalOrError` | anchored | V3ServerAggregateHandle::prepare_exec_attempt<br/><small>routecodex-v3-server/src/lib.rs</small> | V3ServerRequestActivityGate::pause_dispatch<br/><small>routecodex-v3-server/src/session_admission.rs</small> | `v3.managed_server_lifecycle` |
| `v3-restart-cleanup-exact-hooks` | `V3LifecycleRestartExecReentered` → `V3LifecycleRestartHooksReconciled` | anchored | V3ManagedLifecycle::run_managed_child_with_declaration<br/><small>routecodex-v3-lifecycle/src/lib.rs</small> | V3HooksSidecarSupervisor::cleanup_exec_owner<br/><small>routecodex-v3-lifecycle/src/hooks_sidecar.rs</small> | `v3.managed_server_lifecycle` |
| `v3-restart-control-exchange` | `V3Lifecycle02InstanceDeclared` → `V3Lifecycle06LiveControlled` | anchored | send_restart_control<br/><small>routecodex-v3-lifecycle/src/control_plane.rs</small> | send_control_without_timeout<br/><small>routecodex-v3-lifecycle/src/control_plane.rs</small> | `v3.managed_server_lifecycle` |
| `v3-restart-retain-hooks-cleanup-owner` | `V3LifecycleRestartExecReentered` → `V3LifecycleRestartHooksOwnerRetained` | anchored | adopt_exec_restart_declaration_change<br/><small>routecodex-v3-lifecycle/src/exec_restart.rs</small> | V3HooksSidecarSupervisor::retain_exec_owner<br/><small>routecodex-v3-lifecycle/src/hooks_sidecar.rs</small> | `v3.managed_server_lifecycle` |
| `v3-restart-read-retained-hooks-owner` | `V3LifecycleRestartHooksOwnerRetained` → `V3LifecycleRestartHooksOwnerResolved` | anchored | V3HooksSidecarSupervisor::cleanup_exec_owner<br/><small>routecodex-v3-lifecycle/src/hooks_sidecar.rs</small> | pending_hooks_cleanup_directory<br/><small>routecodex-v3-lifecycle/src/hooks_sidecar.rs</small> | `v3.managed_server_lifecycle` |
| `v3-restart-gate-hooks-replacement` | `V3LifecycleRestartHooksOwnerResolved` → `V3LifecycleRestartHooksReconciled` | anchored | start_managed_hooks_sidecar_cancelable<br/><small>routecodex-v3-lifecycle/src/hooks_sidecar.rs</small> | start_configured_hooks_sidecar_with_timeout_and_cancel<br/><small>routecodex-v3-lifecycle/src/hooks_sidecar.rs</small> | `v3.managed_server_lifecycle` |
| `v3-restart-plan-declaration` | `V3Lifecycle06LiveControlled` → `V3Lifecycle01ValidatedConfig` | anchored | control_restart_plan<br/><small>routecodex-v3-lifecycle/src/restart_plan.rs</small> | V3ManagedLifecycle::declaration<br/><small>routecodex-v3-lifecycle/src/lib.rs</small> | `v3.managed_server_lifecycle` |
| `v3-restart-declaration-snapshot` | `V3Lifecycle01ValidatedConfig` → `V3Lifecycle02InstanceDeclared` | anchored | V3ManagedLifecycle::declaration<br/><small>routecodex-v3-lifecycle/src/lib.rs</small> | V3ManagedLifecycle::declaration_with_runtime<br/><small>routecodex-v3-lifecycle/src/lib.rs</small> | `v3.managed_server_lifecycle` |
| `v3-restart-freeze-front` | `V3LifecycleRestartPrepared` → `V3RuntimeHandoffCheckpoint` | anchored | V3ServerAggregateHandle::prepare_exec_attempt<br/><small>routecodex-v3-server/src/lib.rs</small> | V3FrontTransportBroker::freeze<br/><small>routecodex-v3-server/src/restart_handoff.rs</small> | `v3.managed_server_lifecycle` |
| `v3-restart-cleanup-rejected-artifacts` | `V3LifecycleRestartPrepared` → `V3Lifecycle06LiveControlled` | anchored | restart_managed_runtime_in_place<br/><small>routecodex-v3-lifecycle/src/control_plane.rs</small> | cleanup_rejected_restart_handoff<br/><small>routecodex-v3-lifecycle/src/control_plane.rs</small> | `v3.managed_server_lifecycle` |
| `v3-restart-adopt-exact-artifacts` | `V3LifecycleRestartExecReentered` → `V3Lifecycle05IdentityPublished` | anchored | V3ManagedLifecycle::run_managed_child_with_declaration<br/><small>routecodex-v3-lifecycle/src/lib.rs</small> | adopt_exec_restart_declaration_change<br/><small>routecodex-v3-lifecycle/src/exec_restart.rs</small> | `v3.managed_server_lifecycle` |
| `v3-restart-adopt-previous-release-transfer` | `V3LifecycleRestartExecReentered` → `V3Lifecycle05IdentityPublished` | anchored | V3ManagedLifecycle::run_managed_child_with_declaration<br/><small>routecodex-v3-lifecycle/src/lib.rs</small> | adopt_previous_release_restart_declaration_change<br/><small>routecodex-v3-lifecycle/src/exec_restart.rs</small> | `v3.managed_server_lifecycle` |
| `v3-restart-current-shared-adoption-finish` | `V3LifecycleRestartExecReentered` → `V3Lifecycle05IdentityPublished` | anchored | adopt_exec_restart_declaration_change<br/><small>routecodex-v3-lifecycle/src/exec_restart.rs</small> | finish_exec_restart_adoption<br/><small>routecodex-v3-lifecycle/src/exec_restart.rs</small> | `v3.managed_server_lifecycle` |
| `v3-restart-previous-release-shared-adoption-finish` | `V3LifecycleRestartExecReentered` → `V3Lifecycle05IdentityPublished` | anchored | adopt_previous_release_restart_declaration_change<br/><small>routecodex-v3-lifecycle/src/exec_restart.rs</small> | finish_exec_restart_adoption<br/><small>routecodex-v3-lifecycle/src/exec_restart.rs</small> | `v3.managed_server_lifecycle` |
| `v3-stop-settle-terminal-plan` | `V3Lifecycle06LiveControlled` → `V3Lifecycle07GracefullyStopped` | anchored | shutdown_managed_runtime<br/><small>routecodex-v3-lifecycle/src/control_plane.rs</small> | settle_terminal_restart_plan<br/><small>routecodex-v3-lifecycle/src/restart_plan.rs</small> | `v3.managed_server_lifecycle` |
| `v3-forced-stop-verify-custody` | `V3Lifecycle06LiveControlled` → `V3Lifecycle07GracefullyStopped` | anchored | V3ManagedLifecycle::force_stop_after_graceful_timeout<br/><small>routecodex-v3-lifecycle/src/lib.rs</small> | forced_stop_custody<br/><small>routecodex-v3-lifecycle/src/lib.rs</small> | `v3.managed_server_lifecycle` |
| `v3-forced-stop-retire-ordinary-plan` | `V3Lifecycle06LiveControlled` → `V3Lifecycle07GracefullyStopped` | anchored | cleanup_forced_stopped_runtime_state<br/><small>routecodex-v3-lifecycle/src/lib.rs</small> | remove_verified_generation_plan<br/><small>routecodex-v3-lifecycle/src/restart_plan.rs</small> | `v3.managed_server_lifecycle` |
| `v3-restart-cleanup-previous-owner` | `V3Lifecycle05IdentityPublished` → `V3Lifecycle07GracefullyStopped` | anchored | finish_exec_restart_adoption<br/><small>routecodex-v3-lifecycle/src/exec_restart.rs</small> | cleanup_previous_exec_restart_owner<br/><small>routecodex-v3-lifecycle/src/exec_restart.rs</small> | `v3.managed_server_lifecycle` |
| `v3-restart-publish-previous-stopped` | `V3Lifecycle06LiveControlled` → `V3Lifecycle07GracefullyStopped` | anchored | cleanup_previous_exec_restart_owner<br/><small>routecodex-v3-lifecycle/src/exec_restart.rs</small> | write_status<br/><small>routecodex-v3-lifecycle/src/fs_locks.rs</small> | `v3.managed_server_lifecycle` |
| `v3-restart-verify-published-declaration` | `V3LifecycleRestartExecReentered` → `V3Lifecycle02InstanceDeclared` | anchored | V3ManagedLifecycle::run_managed_child_with_declaration<br/><small>routecodex-v3-lifecycle/src/lib.rs</small> | verify_published_declaration<br/><small>routecodex-v3-lifecycle/src/fs_locks.rs</small> | `v3.managed_server_lifecycle` |
| `v3-restart-read-startup-detail` | `V3LifecycleRestartExecReentered` → `V3Lifecycle05IdentityPublished` | anchored | V3ManagedLifecycle::run_managed_child_with_declaration<br/><small>routecodex-v3-lifecycle/src/lib.rs</small> | read_pending_startup_detail<br/><small>routecodex-v3-lifecycle/src/control_plane.rs</small> | `v3.managed_server_lifecycle` |
| `v3-restart-retire-previous-plan` | `V3LifecycleRestartExecReentered` → `V3Lifecycle05IdentityPublished` | anchored | V3ManagedLifecycle::run_managed_child_with_declaration<br/><small>routecodex-v3-lifecycle/src/lib.rs</small> | remove_restart_plan_for_previous_control_identity<br/><small>routecodex-v3-lifecycle/src/restart_plan.rs</small> | `v3.managed_server_lifecycle` |
| `v3-restart-restore-provider-checkpoints` | `V3LifecycleRestartExecReentered` → `V3Lifecycle05IdentityPublished` | anchored | V3ManagedLifecycle::run_managed_child_with_declaration<br/><small>routecodex-v3-lifecycle/src/lib.rs</small> | restore_default_provider_transport_handoff_checkpoints<br/><small>routecodex-v3-runtime/src/kernel/default_transport.rs</small> | `v3.managed_server_lifecycle` |
| `v3-restart-publish-child-status` | `V3LifecycleRestartExecReentered` → `V3Lifecycle06LiveControlled` | anchored | V3ManagedLifecycle::run_managed_child_with_declaration<br/><small>routecodex-v3-lifecycle/src/lib.rs</small> | write_status<br/><small>routecodex-v3-lifecycle/src/fs_locks.rs</small> | `v3.managed_server_lifecycle` |
| `v3-restart-publish-adopted-starting` | `V3Lifecycle05IdentityPublished` → `V3Lifecycle04ChildSpawned` | anchored | adopt_exec_restart_declaration_change<br/><small>routecodex-v3-lifecycle/src/exec_restart.rs</small> | write_status<br/><small>routecodex-v3-lifecycle/src/fs_locks.rs</small> | `v3.managed_server_lifecycle` |
| `v3-restart-wait-sample-persistence` | `V3LifecycleRestartPrepared` → `V3CodexSamplePersistFailureReported` | anchored | V3ServerAggregateHandle::prepare_exec_attempt<br/><small>routecodex-v3-server/src/lib.rs</small> | V3CodexSamplePersistHandle::quiesce_for_exec<br/><small>routecodex-v3-debug/src/sample_store.rs</small> | `v3.managed_server_lifecycle` |
| `v3-restart-drain-quiesced-samples` | `V3LifecycleRestartPrepared` → `V3CodexSamplePersistFailureReported` | anchored | V3CodexSamplePersistHandle::quiesce_for_exec<br/><small>routecodex-v3-debug/src/sample_store.rs</small> | V3CodexSamplePersistHandle::wait_for_drain<br/><small>routecodex-v3-debug/src/sample_store.rs</small> | `v3.managed_server_lifecycle` |
| `v3-restart-start-aggregate` | `V3LifecycleRestartExecReentered` → `V3ServerStartup01ListenerSetPreflight` | anchored | V3ManagedLifecycle::run_managed_child_with_declaration<br/><small>routecodex-v3-lifecycle/src/lib.rs</small> | spawn_v3_server_aggregate_with_admin_and_hooks_sidecar_socket<br/><small>routecodex-v3-server/src/lib.rs</small> | `v3.managed_server_lifecycle` |
| `v3-restart-build-listener-set` | `V3Config05ManifestPublished` → `V3ServerStartup01ListenerSetPreflight` | anchored | spawn_v3_server_aggregate_with_admin_and_hooks_sidecar_socket<br/><small>routecodex-v3-server/src/lib.rs</small> | build_v3_server_startup_01_listener_set_from_config_05<br/><small>routecodex-v3-server/src/lib.rs</small> | `v3.managed_server_lifecycle` |

## v3.runtime_fd_limit

Managed child carries the typed OS descriptor limit and declaration from the same Config snapshot before listener or hooks startup.

Owner feature: `v3.managed_server_lifecycle`

```mermaid
flowchart TD
  subgraph c_17_v3_runtime_fd_limit_m_v3_lifecycle["v3-lifecycle"]
    c_17_v3_runtime_fd_limit_0["v3-lifecycle<br/>V3ManagedLifecycle::run_managed_child<br/><small>routecodex-v3-lifecycle/src/lib.rs</small>"]
    c_17_v3_runtime_fd_limit_1["v3-lifecycle<br/>V3ManagedLifecycle::declaration_with_runtime<br/><small>routecodex-v3-lifecycle/src/lib.rs</small>"]
  end
  c_17_v3_runtime_fd_limit_0 -->|v3-life-runtime-limit<br/>V3Lifecycle01ValidatedConfig → V3Lifecycle04ChildSpawned| c_17_v3_runtime_fd_limit_1
```

| Step | Node edge | Status | Caller | Callee | Owner |
| --- | --- | --- | --- | --- | --- |
| `v3-life-runtime-limit` | `V3Lifecycle01ValidatedConfig` → `V3Lifecycle04ChildSpawned` | anchored | V3ManagedLifecycle::run_managed_child<br/><small>routecodex-v3-lifecycle/src/lib.rs</small> | V3ManagedLifecycle::declaration_with_runtime<br/><small>routecodex-v3-lifecycle/src/lib.rs</small> | `v3.managed_server_lifecycle` |

## v3.server.managed_lifecycle

One Rust owner validates Config, declares aggregate instance identity, locks lifecycle operations, preserves old rcc start takeover for configured listener ports through managed control, foreign managed port-scoped release, and explicit listener PID signals, runs top-level start in the foreground with real Server console, retains hidden detached-child compatibility, publishes PID/control identity, restarts through one in-place exec with a nonce-bound restart plan when executable/snapshot overrides are needed, and gracefully stops the exact instance without broad kill while preserving terminal Codex sample persistence failures in managed status.

Owner feature: `v3.managed_server_lifecycle`
Manifest: `docs/architecture/manifests/v3.managed_server_lifecycle.mainline.yml`

```mermaid
flowchart TD
  subgraph c_18_v3_server_managed_lifecycle_m_v3_cli["v3-cli"]
    c_18_v3_server_managed_lifecycle_10["v3-cli<br/>run_cli<br/><small>routecodex-v3-cli/src/main.rs</small>"]
  end
  subgraph c_18_v3_server_managed_lifecycle_m_v3_lifecycle["v3-lifecycle"]
    c_18_v3_server_managed_lifecycle_0["v3-lifecycle<br/>V3ManagedLifecycle::start<br/><small>routecodex-v3-lifecycle/src/lib.rs</small>"]
    c_18_v3_server_managed_lifecycle_1["v3-lifecycle<br/>V3ManagedLifecycle::declaration<br/><small>routecodex-v3-lifecycle/src/lib.rs</small>"]
    c_18_v3_server_managed_lifecycle_2["v3-lifecycle<br/>acquire_operation_lock<br/><small>routecodex-v3-lifecycle/src/fs_locks.rs</small>"]
    c_18_v3_server_managed_lifecycle_3["v3-lifecycle<br/>Command::spawn<br/><small>routecodex-v3-lifecycle/src/lib.rs</small>"]
    c_18_v3_server_managed_lifecycle_4["v3-lifecycle<br/>V3ManagedLifecycle::run_managed_child<br/><small>routecodex-v3-lifecycle/src/lib.rs</small>"]
    c_18_v3_server_managed_lifecycle_5["v3-lifecycle<br/>write_json_atomic<br/><small>routecodex-v3-lifecycle/src/fs_locks.rs</small>"]
    c_18_v3_server_managed_lifecycle_6["v3-lifecycle<br/>V3ManagedLifecycle::status<br/><small>routecodex-v3-lifecycle/src/lib.rs</small>"]
    c_18_v3_server_managed_lifecycle_7["v3-lifecycle<br/>send_control<br/><small>routecodex-v3-lifecycle/src/control_plane.rs</small>"]
    c_18_v3_server_managed_lifecycle_8["v3-lifecycle<br/>V3ManagedLifecycle::restart<br/><small>routecodex-v3-lifecycle/src/lib.rs</small>"]
    c_18_v3_server_managed_lifecycle_9["v3-lifecycle<br/>send_restart_control<br/><small>routecodex-v3-lifecycle/src/control_plane.rs</small>"]
    c_18_v3_server_managed_lifecycle_11["v3-lifecycle<br/>V3ManagedLifecycle::with_console_enabled<br/><small>routecodex-v3-lifecycle/src/lib.rs</small>"]
    c_18_v3_server_managed_lifecycle_12["v3-lifecycle<br/>V3ManagedLifecycle::stop<br/><small>routecodex-v3-lifecycle/src/lib.rs</small>"]
  end
  subgraph c_18_v3_server_managed_lifecycle_m_v3_server["v3-server"]
    c_18_v3_server_managed_lifecycle_13["v3-server<br/>V3ServerAggregateHandle::shutdown<br/><small>routecodex-v3-server/src/lib.rs</small>"]
  end
  c_18_v3_server_managed_lifecycle_0 -->|v3-life-01<br/>V3Lifecycle01ValidatedConfig → V3Lifecycle02InstanceDeclared| c_18_v3_server_managed_lifecycle_1
  c_18_v3_server_managed_lifecycle_0 -->|v3-life-02<br/>V3Lifecycle02InstanceDeclared → V3Lifecycle03OperationLocked| c_18_v3_server_managed_lifecycle_2
  c_18_v3_server_managed_lifecycle_0 -->|v3-life-03<br/>V3Lifecycle03OperationLocked → V3Lifecycle04ChildSpawned| c_18_v3_server_managed_lifecycle_3
  c_18_v3_server_managed_lifecycle_4 -->|v3-life-04<br/>V3Lifecycle04ChildSpawned → V3Lifecycle05IdentityPublished| c_18_v3_server_managed_lifecycle_5
  c_18_v3_server_managed_lifecycle_6 -->|v3-life-05<br/>V3Lifecycle05IdentityPublished → V3Lifecycle06LiveControlled| c_18_v3_server_managed_lifecycle_7
  c_18_v3_server_managed_lifecycle_8 -->|v3-life-05r<br/>V3Lifecycle06LiveControlled → V3Lifecycle05IdentityPublished| c_18_v3_server_managed_lifecycle_9
  c_18_v3_server_managed_lifecycle_10 -->|v3-life-cli-debug-01<br/>V3Cli01ResolvedDebugIntent → V3Lifecycle06LiveControlled| c_18_v3_server_managed_lifecycle_11
  c_18_v3_server_managed_lifecycle_12 -->|v3-life-06<br/>V3Lifecycle06LiveControlled → V3Lifecycle07GracefullyStopped| c_18_v3_server_managed_lifecycle_13
```

| Step | Node edge | Status | Caller | Callee | Owner |
| --- | --- | --- | --- | --- | --- |
| `v3-life-01` | `V3Lifecycle01ValidatedConfig` → `V3Lifecycle02InstanceDeclared` | anchored | V3ManagedLifecycle::start<br/><small>routecodex-v3-lifecycle/src/lib.rs</small> | V3ManagedLifecycle::declaration<br/><small>routecodex-v3-lifecycle/src/lib.rs</small> | `v3.managed_server_lifecycle` |
| `v3-life-02` | `V3Lifecycle02InstanceDeclared` → `V3Lifecycle03OperationLocked` | anchored | V3ManagedLifecycle::start<br/><small>routecodex-v3-lifecycle/src/lib.rs</small> | acquire_operation_lock<br/><small>routecodex-v3-lifecycle/src/fs_locks.rs</small> | `v3.managed_server_lifecycle` |
| `v3-life-03` | `V3Lifecycle03OperationLocked` → `V3Lifecycle04ChildSpawned` | anchored | V3ManagedLifecycle::start<br/><small>routecodex-v3-lifecycle/src/lib.rs</small> | Command::spawn<br/><small>routecodex-v3-lifecycle/src/lib.rs</small> | `v3.managed_server_lifecycle` |
| `v3-life-04` | `V3Lifecycle04ChildSpawned` → `V3Lifecycle05IdentityPublished` | anchored | V3ManagedLifecycle::run_managed_child<br/><small>routecodex-v3-lifecycle/src/lib.rs</small> | write_json_atomic<br/><small>routecodex-v3-lifecycle/src/fs_locks.rs</small> | `v3.managed_server_lifecycle` |
| `v3-life-05` | `V3Lifecycle05IdentityPublished` → `V3Lifecycle06LiveControlled` | anchored | V3ManagedLifecycle::status<br/><small>routecodex-v3-lifecycle/src/lib.rs</small> | send_control<br/><small>routecodex-v3-lifecycle/src/control_plane.rs</small> | `v3.managed_server_lifecycle` |
| `v3-life-05r` | `V3Lifecycle06LiveControlled` → `V3Lifecycle05IdentityPublished` | anchored | V3ManagedLifecycle::restart<br/><small>routecodex-v3-lifecycle/src/lib.rs</small> | send_restart_control<br/><small>routecodex-v3-lifecycle/src/control_plane.rs</small> | `v3.managed_server_lifecycle` |
| `v3-life-cli-debug-01` | `V3Cli01ResolvedDebugIntent` → `V3Lifecycle06LiveControlled` | anchored | run_cli<br/><small>routecodex-v3-cli/src/main.rs</small> | V3ManagedLifecycle::with_console_enabled<br/><small>routecodex-v3-lifecycle/src/lib.rs</small> | `v3.managed_server_lifecycle` |
| `v3-life-06` | `V3Lifecycle06LiveControlled` → `V3Lifecycle07GracefullyStopped` | anchored | V3ManagedLifecycle::stop<br/><small>routecodex-v3-lifecycle/src/lib.rs</small> | V3ServerAggregateHandle::shutdown<br/><small>routecodex-v3-server/src/lib.rs</small> | `v3.managed_server_lifecycle` |

## v3.user_config.compile

Parallel minimal config.toml parsing and deterministic projection into the existing V3Config02 authoring node; exact filename selection remains Config-owned, reuses the unique Config03-05 compiler, and hands the published Manifest plus source identity to lifecycle without parser retry or runtime-side authoring reads.

Owner feature: `v3.simplified_user_config`

```mermaid
flowchart TD
  subgraph c_19_v3_user_config_compile_m_v3_config["v3-config"]
    c_19_v3_user_config_compile_0["v3-config<br/>V3UserConfigStore::read_routing_selection<br/><small>routecodex-v3-config/src/user_config.rs</small>"]
    c_19_v3_user_config_compile_1["v3-config<br/>parse_v3_user_config_02_routing<br/><small>routecodex-v3-config/src/user_config.rs</small>"]
    c_19_v3_user_config_compile_2["v3-config<br/>V3UserConfigStore::read_authoring<br/><small>routecodex-v3-config/src/user_config.rs</small>"]
    c_19_v3_user_config_compile_3["v3-config<br/>project_v3_user_config_03_authoring<br/><small>routecodex-v3-config/src/user_config.rs</small>"]
    c_19_v3_user_config_compile_5["v3-config<br/>load_v3_config_snapshot_from_path<br/><small>routecodex-v3-config/src/store.rs</small>"]
  end
  subgraph c_19_v3_user_config_compile_m_v3_lifecycle["v3-lifecycle"]
    c_19_v3_user_config_compile_4["v3-lifecycle<br/>V3ManagedLifecycle::declaration<br/><small>routecodex-v3-lifecycle/src/lib.rs</small>"]
  end
  c_19_v3_user_config_compile_0 -->|v3-user-cfg-01<br/>V3UserConfig01FileSource → V3UserConfig02RoutingSelectionParsed| c_19_v3_user_config_compile_1
  c_19_v3_user_config_compile_2 -->|v3-user-cfg-02<br/>V3UserConfig02RoutingSelectionParsed → V3Config02AuthoringParsed| c_19_v3_user_config_compile_3
  c_19_v3_user_config_compile_4 -->|v3-user-cfg-03<br/>V3Config05ManifestPublished → V3Lifecycle01ValidatedConfig| c_19_v3_user_config_compile_5
```

| Step | Node edge | Status | Caller | Callee | Owner |
| --- | --- | --- | --- | --- | --- |
| `v3-user-cfg-01` | `V3UserConfig01FileSource` → `V3UserConfig02RoutingSelectionParsed` | anchored | V3UserConfigStore::read_routing_selection<br/><small>routecodex-v3-config/src/user_config.rs</small> | parse_v3_user_config_02_routing<br/><small>routecodex-v3-config/src/user_config.rs</small> | `v3.simplified_user_config` |
| `v3-user-cfg-02` | `V3UserConfig02RoutingSelectionParsed` → `V3Config02AuthoringParsed` | anchored | V3UserConfigStore::read_authoring<br/><small>routecodex-v3-config/src/user_config.rs</small> | project_v3_user_config_03_authoring<br/><small>routecodex-v3-config/src/user_config.rs</small> | `v3.simplified_user_config` |
| `v3-user-cfg-03` | `V3Config05ManifestPublished` → `V3Lifecycle01ValidatedConfig` | anchored | V3ManagedLifecycle::declaration<br/><small>routecodex-v3-lifecycle/src/lib.rs</small> | load_v3_config_snapshot_from_path<br/><small>routecodex-v3-config/src/store.rs</small> | `v3.simplified_user_config` |

## v3.config.compile

Unique config.v3 read/parse/validate/registry/publish chain; provider secretFile authoring is expanded here into named auth handles without publishing secret values.

Owner feature: `v3.config_interpreter_contract`

```mermaid
flowchart TD
  subgraph c_20_v3_config_compile_m_v3_config["v3-config"]
    c_20_v3_config_compile_0["v3-config<br/>V3ConfigStore::read_authoring<br/><small>routecodex-v3-config/src/store.rs</small>"]
    c_20_v3_config_compile_1["v3-config<br/>parse_v3_config_02_authoring<br/><small>routecodex-v3-config/src/lib.rs</small>"]
    c_20_v3_config_compile_2["v3-config<br/>V3ConfigStore::load_snapshot<br/><small>routecodex-v3-config/src/store.rs</small>"]
    c_20_v3_config_compile_3["v3-config<br/>validate_v3_config_03_schema_from_v3_config_02<br/><small>routecodex-v3-config/src/lib.rs</small>"]
    c_20_v3_config_compile_4["v3-config<br/>build_v3_config_04_resource_registry_from_v3_config_03<br/><small>routecodex-v3-config/src/lib.rs</small>"]
    c_20_v3_config_compile_5["v3-config<br/>publish_v3_config_05_manifest_from_v3_config_04<br/><small>routecodex-v3-config/src/lib.rs</small>"]
  end
  c_20_v3_config_compile_0 -->|v3-cfg-01<br/>V3Config01FileSource → V3Config02AuthoringParsed| c_20_v3_config_compile_1
  c_20_v3_config_compile_2 -->|v3-cfg-02<br/>V3Config02AuthoringParsed → V3Config03SchemaValidated| c_20_v3_config_compile_3
  c_20_v3_config_compile_2 -->|v3-cfg-03<br/>V3Config03SchemaValidated → V3Config04ResourceRegistryBuilt| c_20_v3_config_compile_4
  c_20_v3_config_compile_2 -->|v3-cfg-04<br/>V3Config04ResourceRegistryBuilt → V3Config05ManifestPublished| c_20_v3_config_compile_5
```

| Step | Node edge | Status | Caller | Callee | Owner |
| --- | --- | --- | --- | --- | --- |
| `v3-cfg-01` | `V3Config01FileSource` → `V3Config02AuthoringParsed` | anchored | V3ConfigStore::read_authoring<br/><small>routecodex-v3-config/src/store.rs</small> | parse_v3_config_02_authoring<br/><small>routecodex-v3-config/src/lib.rs</small> | `v3.config_interpreter_contract` |
| `v3-cfg-02` | `V3Config02AuthoringParsed` → `V3Config03SchemaValidated` | anchored | V3ConfigStore::load_snapshot<br/><small>routecodex-v3-config/src/store.rs</small> | validate_v3_config_03_schema_from_v3_config_02<br/><small>routecodex-v3-config/src/lib.rs</small> | `v3.config_interpreter_contract` |
| `v3-cfg-03` | `V3Config03SchemaValidated` → `V3Config04ResourceRegistryBuilt` | anchored | V3ConfigStore::load_snapshot<br/><small>routecodex-v3-config/src/store.rs</small> | build_v3_config_04_resource_registry_from_v3_config_03<br/><small>routecodex-v3-config/src/lib.rs</small> | `v3.config_interpreter_contract` |
| `v3-cfg-04` | `V3Config04ResourceRegistryBuilt` → `V3Config05ManifestPublished` | anchored | V3ConfigStore::load_snapshot<br/><small>routecodex-v3-config/src/store.rs</small> | publish_v3_config_05_manifest_from_v3_config_04<br/><small>routecodex-v3-config/src/lib.rs</small> | `v3.config_interpreter_contract` |

## v3.config.server_manifest_compile.mainline

Config compiles each server authoring entry into the server manifest consumed by publication and startup.

Owner feature: `v3.config_interpreter_contract`

```mermaid
flowchart TD
  subgraph c_21_v3_config_server_manifest_compile_mainline_m_v3_config["v3-config"]
    c_21_v3_config_server_manifest_compile_mainline_0["v3-config<br/>compile_servers<br/><small>routecodex-v3-config/src/validate.rs</small>"]
    c_21_v3_config_server_manifest_compile_mainline_1["v3-config<br/>V3ServerManifest<br/><small>routecodex-v3-config/src/types.rs</small>"]
  end
  c_21_v3_config_server_manifest_compile_mainline_0 -->|v3-config-server-manifest-01<br/>V3ServerAuthoringConfig → V3ServerManifest| c_21_v3_config_server_manifest_compile_mainline_1
```

| Step | Node edge | Status | Caller | Callee | Owner |
| --- | --- | --- | --- | --- | --- |
| `v3-config-server-manifest-01` | `V3ServerAuthoringConfig` → `V3ServerManifest` | anchored | compile_servers<br/><small>routecodex-v3-config/src/validate.rs</small> | V3ServerManifest<br/><small>routecodex-v3-config/src/types.rs</small> | `v3.config_interpreter_contract` |

## v3.config.provider_sse_timeout_projection.mainline

Config compiles and publishes the validated per-provider SSE first-frame timeout consumed by the shared Relay guard and Provider HTTP header-wait transport.

Owner feature: `v3.config_interpreter_contract`

```mermaid
flowchart TD
  subgraph c_22_v3_config_provider_sse_timeout_projection_mainline_m_v3_config["v3-config"]
    c_22_v3_config_provider_sse_timeout_projection_mainline_0["v3-config<br/>compile_providers<br/><small>routecodex-v3-config/src/validate.rs</small>"]
    c_22_v3_config_provider_sse_timeout_projection_mainline_1["v3-config<br/>V3ProviderManifest<br/><small>routecodex-v3-config/src/types.rs</small>"]
  end
  subgraph c_22_v3_config_provider_sse_timeout_projection_mainline_m_v3_provider_responses["v3-provider-responses"]
    c_22_v3_config_provider_sse_timeout_projection_mainline_4["v3-provider-responses<br/>ProviderResponsesTransport::send_http<br/><small>routecodex-v3-provider-responses/src/transport.rs</small>"]
    c_22_v3_config_provider_sse_timeout_projection_mainline_5["v3-provider-responses<br/>send_http_await<br/><small>routecodex-v3-provider-responses/src/shared.rs</small>"]
  end
  subgraph c_22_v3_config_provider_sse_timeout_projection_mainline_m_v3_runtime__hub_v1["v3-runtime::hub_v1"]
    c_22_v3_config_provider_sse_timeout_projection_mainline_2["v3-runtime::hub_v1<br/>execute_v3_relay_runtime_core<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_runtime_core.rs</small>"]
    c_22_v3_config_provider_sse_timeout_projection_mainline_3["v3-runtime::hub_v1<br/>guard_relay_sse_first_frame<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_runtime_core.rs</small>"]
  end
  c_22_v3_config_provider_sse_timeout_projection_mainline_0 -->|v3-config-provider-sse-timeout-01<br/>V3ProviderAuthoringConfig → V3ProviderManifest| c_22_v3_config_provider_sse_timeout_projection_mainline_1
  c_22_v3_config_provider_sse_timeout_projection_mainline_2 -->|v3-config-provider-sse-timeout-02<br/>V3Config05ManifestPublished → V3RelaySseFirstFrameGuard| c_22_v3_config_provider_sse_timeout_projection_mainline_3
  c_22_v3_config_provider_sse_timeout_projection_mainline_4 -->|v3-config-provider-sse-timeout-03<br/>V3Transport13ResponsesHttpRequest → V3ProviderResp14Raw| c_22_v3_config_provider_sse_timeout_projection_mainline_5
```

| Step | Node edge | Status | Caller | Callee | Owner |
| --- | --- | --- | --- | --- | --- |
| `v3-config-provider-sse-timeout-01` | `V3ProviderAuthoringConfig` → `V3ProviderManifest` | anchored | compile_providers<br/><small>routecodex-v3-config/src/validate.rs</small> | V3ProviderManifest<br/><small>routecodex-v3-config/src/types.rs</small> | `v3.config_interpreter_contract` |
| `v3-config-provider-sse-timeout-02` | `V3Config05ManifestPublished` → `V3RelaySseFirstFrameGuard` | anchored | execute_v3_relay_runtime_core<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_runtime_core.rs</small> | guard_relay_sse_first_frame<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_runtime_core.rs</small> | `v3.relay_runtime_core` |
| `v3-config-provider-sse-timeout-03` | `V3Transport13ResponsesHttpRequest` → `V3ProviderResp14Raw` | anchored | ProviderResponsesTransport::send_http<br/><small>routecodex-v3-provider-responses/src/transport.rs</small> | send_http_await<br/><small>routecodex-v3-provider-responses/src/shared.rs</small> | `v3.responses_provider_runtime` |

## v3.config.compact_hub_v1_defaults

Compact user-facing Hub V1 authoring derives the closed fixed pipeline defaults inside routecodex-v3-config before Manifest publication.

Owner feature: `v3.config_interpreter_contract`

```mermaid
flowchart TD
  subgraph c_23_v3_config_compact_hub_v1_defaults_m_v3_config["v3-config"]
    c_23_v3_config_compact_hub_v1_defaults_0["v3-config<br/>parse_v3_config_02_authoring<br/><small>routecodex-v3-config/src/lib.rs</small>"]
    c_23_v3_config_compact_hub_v1_defaults_1["v3-config<br/>V3HubV1AuthoringConfig<br/><small>routecodex-v3-config/src/types.rs</small>"]
    c_23_v3_config_compact_hub_v1_defaults_2["v3-config<br/>validate_v3_config_03_schema_from_v3_config_02<br/><small>routecodex-v3-config/src/lib.rs</small>"]
    c_23_v3_config_compact_hub_v1_defaults_3["v3-config<br/>default_hub_v1_authoring<br/><small>routecodex-v3-config/src/defaults.rs</small>"]
    c_23_v3_config_compact_hub_v1_defaults_4["v3-config<br/>default_server_execution<br/><small>routecodex-v3-config/src/defaults.rs</small>"]
    c_23_v3_config_compact_hub_v1_defaults_5["v3-config<br/>compact_native_hub_v1_authoring_derives_closed_internal_defaults<br/><small>routecodex-v3-config/tests/config_v3_contract.rs</small>"]
    c_23_v3_config_compact_hub_v1_defaults_6["v3-config<br/>compile_v3_config_05_manifest<br/><small>routecodex-v3-config/src/lib.rs</small>"]
  end
  c_23_v3_config_compact_hub_v1_defaults_0 -->|v3-cfg-compact-01<br/>V3Config02AuthoringParsed → V3HubV1CompactAuthoringAccepted| c_23_v3_config_compact_hub_v1_defaults_1
  c_23_v3_config_compact_hub_v1_defaults_2 -->|v3-cfg-compact-02<br/>V3HubV1CompactAuthoringAccepted → V3Config03SchemaValidated| c_23_v3_config_compact_hub_v1_defaults_3
  c_23_v3_config_compact_hub_v1_defaults_2 -->|v3-cfg-compact-03<br/>V3HubV1CompactAuthoringAccepted → V3Config03SchemaValidated| c_23_v3_config_compact_hub_v1_defaults_4
  c_23_v3_config_compact_hub_v1_defaults_5 -->|v3-cfg-compact-04<br/>V3Config03SchemaValidated → V3Config05ManifestPublished| c_23_v3_config_compact_hub_v1_defaults_6
```

| Step | Node edge | Status | Caller | Callee | Owner |
| --- | --- | --- | --- | --- | --- |
| `v3-cfg-compact-01` | `V3Config02AuthoringParsed` → `V3HubV1CompactAuthoringAccepted` | anchored | parse_v3_config_02_authoring<br/><small>routecodex-v3-config/src/lib.rs</small> | V3HubV1AuthoringConfig<br/><small>routecodex-v3-config/src/types.rs</small> | `v3.config_interpreter_contract` |
| `v3-cfg-compact-02` | `V3HubV1CompactAuthoringAccepted` → `V3Config03SchemaValidated` | anchored | validate_v3_config_03_schema_from_v3_config_02<br/><small>routecodex-v3-config/src/lib.rs</small> | default_hub_v1_authoring<br/><small>routecodex-v3-config/src/defaults.rs</small> | `v3.config_interpreter_contract` |
| `v3-cfg-compact-03` | `V3HubV1CompactAuthoringAccepted` → `V3Config03SchemaValidated` | anchored | validate_v3_config_03_schema_from_v3_config_02<br/><small>routecodex-v3-config/src/lib.rs</small> | default_server_execution<br/><small>routecodex-v3-config/src/defaults.rs</small> | `v3.config_interpreter_contract` |
| `v3-cfg-compact-04` | `V3Config03SchemaValidated` → `V3Config05ManifestPublished` | anchored | compact_native_hub_v1_authoring_derives_closed_internal_defaults<br/><small>routecodex-v3-config/tests/config_v3_contract.rs</small> | compile_v3_config_05_manifest<br/><small>routecodex-v3-config/src/lib.rs</small> | `v3.config_interpreter_contract` |

## v3.models.capability_catalog

Config expands the current listener route-group model refs; Server projects those refs plus stable built-in Codex ModelInfo metadata through the read-only /v1/models endpoint.

Owner feature: `v3.models_capability_catalog`

```mermaid
flowchart TD
  subgraph c_24_v3_models_capability_catalog_m_v3_config["v3-config"]
    c_24_v3_models_capability_catalog_1["v3-config<br/>collect_v3_route_group_catalog_model_refs<br/><small>routecodex-v3-config/src/lib.rs</small>"]
  end
  subgraph c_24_v3_models_capability_catalog_m_v3_server["v3-server"]
    c_24_v3_models_capability_catalog_0["v3-server<br/>build_v3_models_catalog<br/><small>routecodex-v3-server/src/models_catalog.rs</small>"]
    c_24_v3_models_capability_catalog_2["v3-server<br/>models_endpoint<br/><small>routecodex-v3-server/src/lib.rs</small>"]
    c_24_v3_models_capability_catalog_3["v3-server<br/>json_response<br/><small>routecodex-v3-server/src/frame_builders.rs</small>"]
  end
  c_24_v3_models_capability_catalog_0 -->|v3-models-01<br/>V3Config05ManifestPublished → V3Models01RouteGroupScopedRefs| c_24_v3_models_capability_catalog_1
  c_24_v3_models_capability_catalog_2 -->|v3-models-02<br/>V3Models01RouteGroupScopedRefs → V3Models02CodexCapabilityProjected| c_24_v3_models_capability_catalog_0
  c_24_v3_models_capability_catalog_2 -->|v3-models-03<br/>V3Models02CodexCapabilityProjected → V3Models03HttpResponse| c_24_v3_models_capability_catalog_3
```

| Step | Node edge | Status | Caller | Callee | Owner |
| --- | --- | --- | --- | --- | --- |
| `v3-models-01` | `V3Config05ManifestPublished` → `V3Models01RouteGroupScopedRefs` | anchored | build_v3_models_catalog<br/><small>routecodex-v3-server/src/models_catalog.rs</small> | collect_v3_route_group_catalog_model_refs<br/><small>routecodex-v3-config/src/lib.rs</small> | `v3.models_capability_catalog` |
| `v3-models-02` | `V3Models01RouteGroupScopedRefs` → `V3Models02CodexCapabilityProjected` | anchored | models_endpoint<br/><small>routecodex-v3-server/src/lib.rs</small> | build_v3_models_catalog<br/><small>routecodex-v3-server/src/models_catalog.rs</small> | `v3.models_capability_catalog` |
| `v3-models-03` | `V3Models02CodexCapabilityProjected` → `V3Models03HttpResponse` | anchored | models_endpoint<br/><small>routecodex-v3-server/src/lib.rs</small> | json_response<br/><small>routecodex-v3-server/src/frame_builders.rs</small> | `v3.models_capability_catalog` |

## v3.entry_protocol_endpoint_binding.mainline

Review/gate chain binding V3 business endpoint exposure to closed entry protocols, execution mode, implementation status, and owner before Server dispatch.

Owner feature: `v3.entry_protocol_endpoint_binding`
Manifest: `docs/architecture/manifests/v3.entry_protocol_endpoint_binding.mainline.yml`

```mermaid
flowchart TD
  subgraph c_25_v3_entry_protocol_endpoint_binding_mainline_m_docs__manifest["docs::manifest"]
    c_25_v3_entry_protocol_endpoint_binding_mainline_1["docs::manifest<br/>v3.entry_protocol_endpoint_binding.mainline<br/><small>docs/architecture/manifests/v3.entry_protocol_endpoint_binding.mainline.yml</small>"]
  end
  subgraph c_25_v3_entry_protocol_endpoint_binding_mainline_m_v3_config["v3-config"]
    c_25_v3_entry_protocol_endpoint_binding_mainline_0["v3-config<br/>compile_entry_protocol_bindings<br/><small>routecodex-v3-config/src/validate.rs</small>"]
    c_25_v3_entry_protocol_endpoint_binding_mainline_2["v3-config<br/>V3HubV1Manifest::entry_protocol_binding_for_endpoint<br/><small>routecodex-v3-config/src/types.rs</small>"]
    c_25_v3_entry_protocol_endpoint_binding_mainline_3["v3-config<br/>V3EntryProtocolBindingManifest<br/><small>routecodex-v3-config/src/types.rs</small>"]
  end
  subgraph c_25_v3_entry_protocol_endpoint_binding_mainline_m_v3_server["v3-server"]
    c_25_v3_entry_protocol_endpoint_binding_mainline_4["v3-server<br/>pending_endpoint<br/><small>routecodex-v3-server/src/lib.rs</small>"]
    c_25_v3_entry_protocol_endpoint_binding_mainline_5["v3-server<br/>execute_v3_non_responses_protocol_branch<br/><small>routecodex-v3-server/src/endpoint_handlers.rs</small>"]
    c_25_v3_entry_protocol_endpoint_binding_mainline_6["v3-server<br/>execute_v3_gemini_direct_server_outcome<br/><small>routecodex-v3-server/src/executors.rs</small>"]
  end
  c_25_v3_entry_protocol_endpoint_binding_mainline_0 -->|v3-entry-bind-01<br/>V3Config05ManifestPublished → V3EntryBind01EndpointPatternDeclared| c_25_v3_entry_protocol_endpoint_binding_mainline_1
  c_25_v3_entry_protocol_endpoint_binding_mainline_2 -->|v3-entry-bind-02<br/>V3EntryBind01EndpointPatternDeclared → V3EntryBind02ProtocolResolved| c_25_v3_entry_protocol_endpoint_binding_mainline_3
  c_25_v3_entry_protocol_endpoint_binding_mainline_4 -->|v3-entry-bind-03<br/>V3EntryBind02ProtocolResolved → V3EntryBind03ServerEnablementChecked| c_25_v3_entry_protocol_endpoint_binding_mainline_2
  c_25_v3_entry_protocol_endpoint_binding_mainline_5 -->|v3-entry-bind-04<br/>V3EntryBind03ServerEnablementChecked → V3EntryBind04ExecutionBindingProjected| c_25_v3_entry_protocol_endpoint_binding_mainline_6
```

| Step | Node edge | Status | Caller | Callee | Owner |
| --- | --- | --- | --- | --- | --- |
| `v3-entry-bind-01` | `V3Config05ManifestPublished` → `V3EntryBind01EndpointPatternDeclared` | anchored | compile_entry_protocol_bindings<br/><small>routecodex-v3-config/src/validate.rs</small> | v3.entry_protocol_endpoint_binding.mainline<br/><small>docs/architecture/manifests/v3.entry_protocol_endpoint_binding.mainline.yml</small> | `v3.entry_protocol_endpoint_binding` |
| `v3-entry-bind-02` | `V3EntryBind01EndpointPatternDeclared` → `V3EntryBind02ProtocolResolved` | anchored | V3HubV1Manifest::entry_protocol_binding_for_endpoint<br/><small>routecodex-v3-config/src/types.rs</small> | V3EntryProtocolBindingManifest<br/><small>routecodex-v3-config/src/types.rs</small> | `v3.entry_protocol_endpoint_binding` |
| `v3-entry-bind-03` | `V3EntryBind02ProtocolResolved` → `V3EntryBind03ServerEnablementChecked` | anchored | pending_endpoint<br/><small>routecodex-v3-server/src/lib.rs</small> | V3HubV1Manifest::entry_protocol_binding_for_endpoint<br/><small>routecodex-v3-config/src/types.rs</small> | `v3.entry_protocol_endpoint_binding` |
| `v3-entry-bind-04` | `V3EntryBind03ServerEnablementChecked` → `V3EntryBind04ExecutionBindingProjected` | anchored | execute_v3_non_responses_protocol_branch<br/><small>routecodex-v3-server/src/endpoint_handlers.rs</small> | execute_v3_gemini_direct_server_outcome<br/><small>routecodex-v3-server/src/executors.rs</small> | `v3.entry_protocol_endpoint_binding` |

## v3.hub_pipeline.v1.hook_registry_compile

Runtime borrows deterministic resource/hook declarations only from V3Config05ManifestPublished and binds every fixed node entry/exit slot to the closed Rust static catalog.

Owner feature: `v3.hub_relay_runtime_resources_hooks`

```mermaid
flowchart TD
  subgraph c_26_v3_hub_pipeline_v1_hook_registry_compile_m_v3_runtime["v3-runtime"]
    c_26_v3_hub_pipeline_v1_hook_registry_compile_0["v3-runtime<br/>runtime_consumes_published_manifest_resources_and_typed_optional_noop<br/><small>routecodex-v3-runtime/tests/hub_v1_h1_contract.rs</small>"]
  end
  subgraph c_26_v3_hub_pipeline_v1_hook_registry_compile_m_v3_runtime__hub_v1["v3-runtime::hub_v1"]
    c_26_v3_hub_pipeline_v1_hook_registry_compile_1["v3-runtime::hub_v1<br/>compile_v3_hub_v1_static_registry_from_config<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/resource_hooks.rs</small>"]
  end
  c_26_v3_hub_pipeline_v1_hook_registry_compile_0 -->|v3-hub-hook-compile-01<br/>V3Config05ManifestPublished → V3HubStaticHookRegistry| c_26_v3_hub_pipeline_v1_hook_registry_compile_1
```

| Step | Node edge | Status | Caller | Callee | Owner |
| --- | --- | --- | --- | --- | --- |
| `v3-hub-hook-compile-01` | `V3Config05ManifestPublished` → `V3HubStaticHookRegistry` | anchored | runtime_consumes_published_manifest_resources_and_typed_optional_noop<br/><small>routecodex-v3-runtime/tests/hub_v1_h1_contract.rs</small> | compile_v3_hub_v1_static_registry_from_config<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/resource_hooks.rs</small> | `v3.hub_relay_runtime_resources_hooks` |

## v3.responses_direct.required_mainline

Required no-shortcut lifecycle. P6 is source-bound from Server03 through Server16; protocol execution planning decides initial Direct-or-Relay from the selected Target10, and provider-failure reselection may recompute that decision for the newly selected Target10 without re-entering the Router.

Owner feature: `v3.responses_direct_mvp_architecture`

```mermaid
flowchart TD
  subgraph c_27_v3_responses_direct_required_mainline_m_v3_provider_responses["v3-provider-responses"]
    c_27_v3_responses_direct_required_mainline_15["v3-provider-responses<br/>build_v3_provider_12_responses_wire_payload<br/><small>routecodex-v3-provider-responses/src/wire.rs</small>"]
    c_27_v3_responses_direct_required_mainline_17["v3-provider-responses<br/>build_v3_transport_13_responses_http_request_from_v3_provider_12<br/><small>routecodex-v3-provider-responses/src/transport.rs</small>"]
    c_27_v3_responses_direct_required_mainline_18["v3-provider-responses<br/>ReqwestResponsesTransport::send<br/><small>routecodex-v3-provider-responses/src/transport.rs</small>"]
    c_27_v3_responses_direct_required_mainline_19["v3-provider-responses<br/>V3ProviderResp14Raw::from_json<br/><small>routecodex-v3-provider-responses/src/raw_response.rs</small>"]
  end
  subgraph c_27_v3_responses_direct_required_mainline_m_v3_runtime["v3-runtime"]
    c_27_v3_responses_direct_required_mainline_1["v3-runtime<br/>build_v3_server_03_http_request_raw<br/><small>routecodex-v3-runtime/src/nodes.rs</small>"]
    c_27_v3_responses_direct_required_mainline_2["v3-runtime<br/>execute_v3_p5_routing_runtime<br/><small>routecodex-v3-runtime/src/foundation.rs</small>"]
    c_27_v3_responses_direct_required_mainline_3["v3-runtime<br/>build_v3_req_04_standardized_responses_from_v3_server_03<br/><small>routecodex-v3-runtime/src/nodes.rs</small>"]
    c_27_v3_responses_direct_required_mainline_10["v3-runtime<br/>plan_v3_responses_protocol_execution_with_captured_target<br/><small>routecodex-v3-runtime/src/kernel/direct_protocol_plan.rs</small>"]
    c_27_v3_responses_direct_required_mainline_11["v3-runtime<br/>build_v3_execution_11_protocol_decision_from_v3_target_10<br/><small>routecodex-v3-runtime/src/nodes.rs</small>"]
    c_27_v3_responses_direct_required_mainline_12["v3-runtime<br/>execute_v3_responses_direct_runtime_kernel<br/><small>routecodex-v3-runtime/src/kernel.rs</small>"]
    c_27_v3_responses_direct_required_mainline_13["v3-runtime<br/>responses_direct_route_hook<br/><small>routecodex-v3-runtime/src/hooks.rs</small>"]
    c_27_v3_responses_direct_required_mainline_14["v3-runtime<br/>responses_direct_request_projection_hook<br/><small>routecodex-v3-runtime/src/hooks.rs</small>"]
    c_27_v3_responses_direct_required_mainline_16["v3-runtime<br/>responses_direct_provider_transport_hook<br/><small>routecodex-v3-runtime/src/hooks.rs</small>"]
    c_27_v3_responses_direct_required_mainline_20["v3-runtime<br/>execute_v3_responses_direct_runtime_kernel_core_resident<br/><small>routecodex-v3-runtime/src/kernel.rs</small>"]
    c_27_v3_responses_direct_required_mainline_21["v3-runtime<br/>responses_direct_response_projection_hook_with_context<br/><small>routecodex-v3-runtime/src/hooks.rs</small>"]
    c_27_v3_responses_direct_required_mainline_22["v3-runtime<br/>V3ResponsesDirectRuntimeOutput<br/><small>routecodex-v3-runtime/src/kernel.rs</small>"]
  end
  subgraph c_27_v3_responses_direct_required_mainline_m_v3_server["v3-server"]
    c_27_v3_responses_direct_required_mainline_0["v3-server<br/>pending_endpoint<br/><small>routecodex-v3-server/src/endpoint_handlers.rs</small>"]
    c_27_v3_responses_direct_required_mainline_23["v3-server<br/>build_v3_server_16_http_frame_from_v3_resp_15<br/><small>routecodex-v3-server/src/frame_builders.rs</small>"]
  end
  subgraph c_27_v3_responses_direct_required_mainline_m_v3_target["v3-target"]
    c_27_v3_responses_direct_required_mainline_7["v3-target<br/>V3TargetInterpreter::classify_kind<br/><small>routecodex-v3-target/src/lib.rs</small>"]
    c_27_v3_responses_direct_required_mainline_8["v3-target<br/>V3TargetInterpreter::expand_candidates<br/><small>routecodex-v3-target/src/lib.rs</small>"]
    c_27_v3_responses_direct_required_mainline_9["v3-target<br/>V3TargetInterpreter::select_available<br/><small>routecodex-v3-target/src/lib.rs</small>"]
  end
  subgraph c_27_v3_responses_direct_required_mainline_m_v3_virtual_router["v3-virtual-router"]
    c_27_v3_responses_direct_required_mainline_4["v3-virtual-router<br/>V3VirtualRouter::classify_request_with_facts<br/><small>routecodex-v3-virtual-router/src/lib.rs</small>"]
    c_27_v3_responses_direct_required_mainline_5["v3-virtual-router<br/>V3VirtualRouter::resolve_route_pool_plan<br/><small>routecodex-v3-virtual-router/src/lib.rs</small>"]
    c_27_v3_responses_direct_required_mainline_6["v3-virtual-router<br/>V3VirtualRouter::hit_opaque_target_plan_once<br/><small>routecodex-v3-virtual-router/src/lib.rs</small>"]
  end
  c_27_v3_responses_direct_required_mainline_0 -->|v3-rd-01<br/>V3Config05ManifestPublished → V3Server03HttpRequestRaw| c_27_v3_responses_direct_required_mainline_1
  c_27_v3_responses_direct_required_mainline_2 -->|v3-rd-02<br/>V3Server03HttpRequestRaw → V3Req04StandardizedResponses| c_27_v3_responses_direct_required_mainline_3
  c_27_v3_responses_direct_required_mainline_2 -->|v3-rd-03<br/>V3Req04StandardizedResponses → V3Router05RequestClassified| c_27_v3_responses_direct_required_mainline_4
  c_27_v3_responses_direct_required_mainline_2 -->|v3-rd-04<br/>V3Router05RequestClassified → V3Router06RoutePoolResolved| c_27_v3_responses_direct_required_mainline_5
  c_27_v3_responses_direct_required_mainline_2 -->|v3-rd-04-single-pool<br/>V3Router05RequestClassified → V3Router06RoutePoolResolved| c_27_v3_responses_direct_required_mainline_5
  c_27_v3_responses_direct_required_mainline_2 -->|v3-rd-05<br/>V3Router06RoutePoolResolved → V3Router07OpaqueTargetHitOnce| c_27_v3_responses_direct_required_mainline_6
  c_27_v3_responses_direct_required_mainline_2 -->|v3-rd-06<br/>V3Router07OpaqueTargetHitOnce → V3Target08KindClassified| c_27_v3_responses_direct_required_mainline_7
  c_27_v3_responses_direct_required_mainline_2 -->|v3-rd-07<br/>V3Target08KindClassified → V3Target09CandidateSetExpanded| c_27_v3_responses_direct_required_mainline_8
  c_27_v3_responses_direct_required_mainline_2 -->|v3-rd-08<br/>V3Target09CandidateSetExpanded → V3Target10ConcreteProviderSelected| c_27_v3_responses_direct_required_mainline_9
  c_27_v3_responses_direct_required_mainline_10 -->|v3-rd-09<br/>V3Target10ConcreteProviderSelected → V3Execution11ProtocolDecision| c_27_v3_responses_direct_required_mainline_11
  c_27_v3_responses_direct_required_mainline_12 -->|v3-rd-09-direct-policy<br/>V3Execution11ProtocolDecision → V3ResponsesDirect11Policy| c_27_v3_responses_direct_required_mainline_13
  c_27_v3_responses_direct_required_mainline_14 -->|v3-rd-10<br/>V3ResponsesDirect11Policy → V3Provider12ResponsesWirePayload| c_27_v3_responses_direct_required_mainline_15
  c_27_v3_responses_direct_required_mainline_16 -->|v3-rd-11<br/>V3Provider12ResponsesWirePayload → V3Transport13ResponsesHttpRequest| c_27_v3_responses_direct_required_mainline_17
  c_27_v3_responses_direct_required_mainline_18 -->|v3-rd-12<br/>V3Transport13ResponsesHttpRequest → V3ProviderResp14Raw| c_27_v3_responses_direct_required_mainline_19
  c_27_v3_responses_direct_required_mainline_20 -->|v3-rd-13<br/>V3ProviderResp14Raw → V3DirectResp14ProviderProjectionPrepared| c_27_v3_responses_direct_required_mainline_21
  c_27_v3_responses_direct_required_mainline_12 -->|v3-rd-14<br/>V3DirectResp14ProviderProjectionPrepared → V3DirectResp15ClientPayloadReady| c_27_v3_responses_direct_required_mainline_22
  c_27_v3_responses_direct_required_mainline_12 -->|v3-rd-15<br/>V3DirectResp15ClientPayloadReady → V3Resp15ClientPayload| c_27_v3_responses_direct_required_mainline_22
  c_27_v3_responses_direct_required_mainline_0 -->|v3-rd-16<br/>V3Resp15ClientPayload → V3Server16HttpFrame| c_27_v3_responses_direct_required_mainline_23
```

| Step | Node edge | Status | Caller | Callee | Owner |
| --- | --- | --- | --- | --- | --- |
| `v3-rd-01` | `V3Config05ManifestPublished` → `V3Server03HttpRequestRaw` | anchored | pending_endpoint<br/><small>routecodex-v3-server/src/endpoint_handlers.rs</small> | build_v3_server_03_http_request_raw<br/><small>routecodex-v3-runtime/src/nodes.rs</small> | `v3.virtual_router_target_interpreter` |
| `v3-rd-02` | `V3Server03HttpRequestRaw` → `V3Req04StandardizedResponses` | anchored | execute_v3_p5_routing_runtime<br/><small>routecodex-v3-runtime/src/foundation.rs</small> | build_v3_req_04_standardized_responses_from_v3_server_03<br/><small>routecodex-v3-runtime/src/nodes.rs</small> | `v3.virtual_router_target_interpreter` |
| `v3-rd-03` | `V3Req04StandardizedResponses` → `V3Router05RequestClassified` | anchored | execute_v3_p5_routing_runtime<br/><small>routecodex-v3-runtime/src/foundation.rs</small> | V3VirtualRouter::classify_request_with_facts<br/><small>routecodex-v3-virtual-router/src/lib.rs</small> | `v3.virtual_router_full_function` |
| `v3-rd-04` | `V3Router05RequestClassified` → `V3Router06RoutePoolResolved` | anchored | execute_v3_p5_routing_runtime<br/><small>routecodex-v3-runtime/src/foundation.rs</small> | V3VirtualRouter::resolve_route_pool_plan<br/><small>routecodex-v3-virtual-router/src/lib.rs</small> | `v3.virtual_router_full_function` |
| `v3-rd-04-single-pool` | `V3Router05RequestClassified` → `V3Router06RoutePoolResolved` | anchored | execute_v3_p5_routing_runtime<br/><small>routecodex-v3-runtime/src/foundation.rs</small> | V3VirtualRouter::resolve_route_pool_plan<br/><small>routecodex-v3-virtual-router/src/lib.rs</small> | `v3.virtual_router_full_function` |
| `v3-rd-05` | `V3Router06RoutePoolResolved` → `V3Router07OpaqueTargetHitOnce` | anchored | execute_v3_p5_routing_runtime<br/><small>routecodex-v3-runtime/src/foundation.rs</small> | V3VirtualRouter::hit_opaque_target_plan_once<br/><small>routecodex-v3-virtual-router/src/lib.rs</small> | `v3.virtual_router_full_function` |
| `v3-rd-06` | `V3Router07OpaqueTargetHitOnce` → `V3Target08KindClassified` | anchored | execute_v3_p5_routing_runtime<br/><small>routecodex-v3-runtime/src/foundation.rs</small> | V3TargetInterpreter::classify_kind<br/><small>routecodex-v3-target/src/lib.rs</small> | `v3.virtual_router_target_interpreter` |
| `v3-rd-07` | `V3Target08KindClassified` → `V3Target09CandidateSetExpanded` | anchored | execute_v3_p5_routing_runtime<br/><small>routecodex-v3-runtime/src/foundation.rs</small> | V3TargetInterpreter::expand_candidates<br/><small>routecodex-v3-target/src/lib.rs</small> | `v3.virtual_router_target_interpreter` |
| `v3-rd-08` | `V3Target09CandidateSetExpanded` → `V3Target10ConcreteProviderSelected` | anchored | execute_v3_p5_routing_runtime<br/><small>routecodex-v3-runtime/src/foundation.rs</small> | V3TargetInterpreter::select_available<br/><small>routecodex-v3-target/src/lib.rs</small> | `v3.virtual_router_target_interpreter` |
| `v3-rd-09` | `V3Target10ConcreteProviderSelected` → `V3Execution11ProtocolDecision` | anchored | plan_v3_responses_protocol_execution_with_captured_target<br/><small>routecodex-v3-runtime/src/kernel/direct_protocol_plan.rs</small> | build_v3_execution_11_protocol_decision_from_v3_target_10<br/><small>routecodex-v3-runtime/src/nodes.rs</small> | `v3.responses_direct_mvp_architecture` |
| `v3-rd-09-direct-policy` | `V3Execution11ProtocolDecision` → `V3ResponsesDirect11Policy` | anchored | execute_v3_responses_direct_runtime_kernel<br/><small>routecodex-v3-runtime/src/kernel.rs</small> | responses_direct_route_hook<br/><small>routecodex-v3-runtime/src/hooks.rs</small> | `v3.responses_direct_mvp_architecture` |
| `v3-rd-10` | `V3ResponsesDirect11Policy` → `V3Provider12ResponsesWirePayload` | anchored | responses_direct_request_projection_hook<br/><small>routecodex-v3-runtime/src/hooks.rs</small> | build_v3_provider_12_responses_wire_payload<br/><small>routecodex-v3-provider-responses/src/wire.rs</small> | `v3.responses_provider_runtime` |
| `v3-rd-11` | `V3Provider12ResponsesWirePayload` → `V3Transport13ResponsesHttpRequest` | anchored | responses_direct_provider_transport_hook<br/><small>routecodex-v3-runtime/src/hooks.rs</small> | build_v3_transport_13_responses_http_request_from_v3_provider_12<br/><small>routecodex-v3-provider-responses/src/transport.rs</small> | `v3.responses_provider_runtime` |
| `v3-rd-12` | `V3Transport13ResponsesHttpRequest` → `V3ProviderResp14Raw` | anchored | ReqwestResponsesTransport::send<br/><small>routecodex-v3-provider-responses/src/transport.rs</small> | V3ProviderResp14Raw::from_json<br/><small>routecodex-v3-provider-responses/src/raw_response.rs</small> | `v3.responses_provider_runtime` |
| `v3-rd-13` | `V3ProviderResp14Raw` → `V3DirectResp14ProviderProjectionPrepared` | anchored | execute_v3_responses_direct_runtime_kernel_core_resident<br/><small>routecodex-v3-runtime/src/kernel.rs</small> | responses_direct_response_projection_hook_with_context<br/><small>routecodex-v3-runtime/src/hooks.rs</small> | `v3.responses_direct_mvp_architecture` |
| `v3-rd-14` | `V3DirectResp14ProviderProjectionPrepared` → `V3DirectResp15ClientPayloadReady` | anchored | execute_v3_responses_direct_runtime_kernel<br/><small>routecodex-v3-runtime/src/kernel.rs</small> | V3ResponsesDirectRuntimeOutput<br/><small>routecodex-v3-runtime/src/kernel.rs</small> | `v3.responses_direct_mvp_architecture` |
| `v3-rd-15` | `V3DirectResp15ClientPayloadReady` → `V3Resp15ClientPayload` | anchored | execute_v3_responses_direct_runtime_kernel<br/><small>routecodex-v3-runtime/src/kernel.rs</small> | V3ResponsesDirectRuntimeOutput<br/><small>routecodex-v3-runtime/src/kernel.rs</small> | `v3.responses_direct_mvp_architecture` |
| `v3-rd-16` | `V3Resp15ClientPayload` → `V3Server16HttpFrame` | anchored | pending_endpoint<br/><small>routecodex-v3-server/src/endpoint_handlers.rs</small> | build_v3_server_16_http_frame_from_v3_resp_15<br/><small>routecodex-v3-server/src/frame_builders.rs</small> | `v3.responses_direct_mvp_architecture` |

## v3.hub_pipeline.v1.request

Fixed Hub v1 request topology. All Direct/Relay/target/provider-protocol branches traverse every adjacent node and are supplied by static Rust hooks.

Owner feature: `v3.hub_pipeline_static_skeleton`
Manifest: `docs/architecture/manifests/v3.hub_pipeline.v1.request.mainline.yml`

```mermaid
flowchart TD
  subgraph c_28_v3_hub_pipeline_v1_request_m_v3_runtime__hub_v1["v3-runtime::hub_v1"]
    c_28_v3_hub_pipeline_v1_request_0["v3-runtime::hub_v1<br/>all_adjacent_builders_form_the_fixed_typed_topology<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/tests.rs</small>"]
    c_28_v3_hub_pipeline_v1_request_1["v3-runtime::hub_v1<br/>build_v3_hub_req_inbound_02_result_from_v3_hub_req_inbound_01<br/><small>routecodex-v3-runtime/src/hub_v1/req_inbound_02_normalized.rs</small>"]
    c_28_v3_hub_pipeline_v1_request_2["v3-runtime::hub_v1<br/>build_v3_hub_req_chat_process_04_from_v3_hub_req_inbound_02<br/><small>routecodex-v3-runtime/src/hub_v1/req_chat_process_04_governed.rs</small>"]
    c_28_v3_hub_pipeline_v1_request_3["v3-runtime::hub_v1<br/>build_v3_hub_req_execution_05_from_v3_hub_req_chat_process_04<br/><small>routecodex-v3-runtime/src/hub_v1/req_execution_05_planned.rs</small>"]
    c_28_v3_hub_pipeline_v1_request_4["v3-runtime::hub_v1<br/>build_v3_hub_req_target_06_from_v3_hub_req_execution_05<br/><small>routecodex-v3-runtime/src/hub_v1/req_target_06_resolved.rs</small>"]
    c_28_v3_hub_pipeline_v1_request_5["v3-runtime::hub_v1<br/>build_v3_hub_req_outbound_07_from_v3_hub_req_target_06<br/><small>routecodex-v3-runtime/src/hub_v1/req_outbound_07_provider_semantic.rs</small>"]
    c_28_v3_hub_pipeline_v1_request_6["v3-runtime::hub_v1<br/>build_provider_req_compat_06_from_v3_hub_req_outbound_07<br/><small>routecodex-v3-runtime/src/hub_v1/provider_req_compat_06_provider_compat.rs</small>"]
    c_28_v3_hub_pipeline_v1_request_7["v3-runtime::hub_v1<br/>build_v3_provider_req_outbound_08_wire_from_compat_06<br/><small>routecodex-v3-runtime/src/hub_v1/provider_req_outbound_08_wire_payload.rs</small>"]
    c_28_v3_hub_pipeline_v1_request_8["v3-runtime::hub_v1<br/>run_v3_relay_request_outbound_graph<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_runtime_core.rs</small>"]
    c_28_v3_hub_pipeline_v1_request_9["v3-runtime::hub_v1<br/>construct_provider_transport_request<br/><small>routecodex-v3-runtime/src/hub_v1/provider_compat_shared.rs</small>"]
  end
  c_28_v3_hub_pipeline_v1_request_0 -->|v3-hub-req-01<br/>V3HubReqInbound01ClientRaw → V3HubReqInbound02Normalized| c_28_v3_hub_pipeline_v1_request_1
  c_28_v3_hub_pipeline_v1_request_0 -->|v3-hub-req-02<br/>V3HubReqInbound02Normalized → V3HubReqChatProcess04Governed| c_28_v3_hub_pipeline_v1_request_2
  c_28_v3_hub_pipeline_v1_request_0 -->|v3-hub-req-03<br/>V3HubReqChatProcess04Governed → V3HubReqExecution05Planned| c_28_v3_hub_pipeline_v1_request_3
  c_28_v3_hub_pipeline_v1_request_0 -->|v3-hub-req-04<br/>V3HubReqExecution05Planned → V3HubReqTarget06Resolved| c_28_v3_hub_pipeline_v1_request_4
  c_28_v3_hub_pipeline_v1_request_0 -->|v3-hub-req-05<br/>V3HubReqTarget06Resolved → V3HubReqOutbound07ProviderSemantic| c_28_v3_hub_pipeline_v1_request_5
  c_28_v3_hub_pipeline_v1_request_0 -->|v3-hub-req-06<br/>V3HubReqOutbound07ProviderSemantic → ProviderReqCompat06ProviderCompat| c_28_v3_hub_pipeline_v1_request_6
  c_28_v3_hub_pipeline_v1_request_0 -->|v3-hub-req-07<br/>ProviderReqCompat06ProviderCompat → V3ProviderReqOutbound08WirePayload| c_28_v3_hub_pipeline_v1_request_7
  c_28_v3_hub_pipeline_v1_request_8 -->|v3-hub-req-08<br/>V3ProviderReqOutbound08WirePayload → V3ProviderReqOutbound09TransportRequest| c_28_v3_hub_pipeline_v1_request_9
```

| Step | Node edge | Status | Caller | Callee | Owner |
| --- | --- | --- | --- | --- | --- |
| `v3-hub-req-01` | `V3HubReqInbound01ClientRaw` → `V3HubReqInbound02Normalized` | anchored | all_adjacent_builders_form_the_fixed_typed_topology<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/tests.rs</small> | build_v3_hub_req_inbound_02_result_from_v3_hub_req_inbound_01<br/><small>routecodex-v3-runtime/src/hub_v1/req_inbound_02_normalized.rs</small> | `v3.hub_pipeline_static_skeleton` |
| `v3-hub-req-02` | `V3HubReqInbound02Normalized` → `V3HubReqChatProcess04Governed` | anchored | all_adjacent_builders_form_the_fixed_typed_topology<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/tests.rs</small> | build_v3_hub_req_chat_process_04_from_v3_hub_req_inbound_02<br/><small>routecodex-v3-runtime/src/hub_v1/req_chat_process_04_governed.rs</small> | `v3.hub_pipeline_static_skeleton` |
| `v3-hub-req-03` | `V3HubReqChatProcess04Governed` → `V3HubReqExecution05Planned` | anchored | all_adjacent_builders_form_the_fixed_typed_topology<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/tests.rs</small> | build_v3_hub_req_execution_05_from_v3_hub_req_chat_process_04<br/><small>routecodex-v3-runtime/src/hub_v1/req_execution_05_planned.rs</small> | `v3.hub_pipeline_static_skeleton` |
| `v3-hub-req-04` | `V3HubReqExecution05Planned` → `V3HubReqTarget06Resolved` | anchored | all_adjacent_builders_form_the_fixed_typed_topology<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/tests.rs</small> | build_v3_hub_req_target_06_from_v3_hub_req_execution_05<br/><small>routecodex-v3-runtime/src/hub_v1/req_target_06_resolved.rs</small> | `v3.hub_pipeline_static_skeleton` |
| `v3-hub-req-05` | `V3HubReqTarget06Resolved` → `V3HubReqOutbound07ProviderSemantic` | anchored | all_adjacent_builders_form_the_fixed_typed_topology<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/tests.rs</small> | build_v3_hub_req_outbound_07_from_v3_hub_req_target_06<br/><small>routecodex-v3-runtime/src/hub_v1/req_outbound_07_provider_semantic.rs</small> | `v3.hub_pipeline_static_skeleton` |
| `v3-hub-req-06` | `V3HubReqOutbound07ProviderSemantic` → `ProviderReqCompat06ProviderCompat` | anchored | all_adjacent_builders_form_the_fixed_typed_topology<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/tests.rs</small> | build_provider_req_compat_06_from_v3_hub_req_outbound_07<br/><small>routecodex-v3-runtime/src/hub_v1/provider_req_compat_06_provider_compat.rs</small> | `v3.hub_pipeline_static_skeleton` |
| `v3-hub-req-07` | `ProviderReqCompat06ProviderCompat` → `V3ProviderReqOutbound08WirePayload` | anchored | all_adjacent_builders_form_the_fixed_typed_topology<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/tests.rs</small> | build_v3_provider_req_outbound_08_wire_from_compat_06<br/><small>routecodex-v3-runtime/src/hub_v1/provider_req_outbound_08_wire_payload.rs</small> | `v3.hub_pipeline_static_skeleton` |
| `v3-hub-req-08` | `V3ProviderReqOutbound08WirePayload` → `V3ProviderReqOutbound09TransportRequest` | anchored | run_v3_relay_request_outbound_graph<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_runtime_core.rs</small> | construct_provider_transport_request<br/><small>routecodex-v3-runtime/src/hub_v1/provider_compat_shared.rs</small> | `v3.hub_pipeline_static_skeleton` |

## v3.provider_tool_markup.direct_parser_binding

The Direct payload hook consumes the shared pure grammar inside its existing projection stage; this binding adds no runtime stage.

Owner feature: `v3.responses_direct_mvp_architecture`

```mermaid
flowchart TD
  subgraph c_29_v3_provider_tool_markup_direct_parser_binding_m_routecodex_v3_protocols["routecodex-v3-protocols"]
    c_29_v3_provider_tool_markup_direct_parser_binding_0["routecodex-v3-protocols<br/>normalize_with_protected<br/><small>routecodex-v3-protocols/src/tool_markup/harvest.rs</small>"]
    c_29_v3_provider_tool_markup_direct_parser_binding_1["routecodex-v3-protocols<br/>scan_tool_markup<br/><small>routecodex-v3-protocols/src/tool_markup/parser.rs</small>"]
  end
  c_29_v3_provider_tool_markup_direct_parser_binding_0 -->|v3-tool-markup-direct-parser<br/>V3ProviderResp14Raw → V3DirectResp14ProviderProjectionPrepared| c_29_v3_provider_tool_markup_direct_parser_binding_1
```

| Step | Node edge | Status | Caller | Callee | Owner |
| --- | --- | --- | --- | --- | --- |
| `v3-tool-markup-direct-parser` | `V3ProviderResp14Raw` → `V3DirectResp14ProviderProjectionPrepared` | anchored | normalize_with_protected<br/><small>routecodex-v3-protocols/src/tool_markup/harvest.rs</small> | scan_tool_markup<br/><small>routecodex-v3-protocols/src/tool_markup/parser.rs</small> | `v3.responses_direct_mvp_architecture` |

## v3.provider_tool_markup.relay_parser_bindings

Relay Resp03 consumes the same pure grammar and its typed attempt context inside the existing response stage, with one payload rewrite owner and no new runtime stage.

Owner feature: `v3.anthropic_control_text_resp03`

```mermaid
flowchart TD
  subgraph c_30_v3_provider_tool_markup_relay_parser_bindings_m_routecodex_v3_protocols["routecodex-v3-protocols"]
    c_30_v3_provider_tool_markup_relay_parser_bindings_1["routecodex-v3-protocols<br/>scan_tool_markup<br/><small>routecodex-v3-protocols/src/tool_markup/parser.rs</small>"]
  end
  subgraph c_30_v3_provider_tool_markup_relay_parser_bindings_m_v3_runtime["v3-runtime"]
    c_30_v3_provider_tool_markup_relay_parser_bindings_4["v3-runtime<br/>project_v3_thinking_tag_text_with_tools<br/><small>routecodex-v3-runtime/src/shared_direct_thinking_compat.rs</small>"]
  end
  subgraph c_30_v3_provider_tool_markup_relay_parser_bindings_m_v3_runtime__hub_v1["v3-runtime::hub_v1"]
    c_30_v3_provider_tool_markup_relay_parser_bindings_0["v3-runtime::hub_v1<br/>strip_v3_relay_control_marker_text<br/><small>routecodex-v3-runtime/src/hub_v1/resp_chat_process_03_governed.rs</small>"]
    c_30_v3_provider_tool_markup_relay_parser_bindings_2["v3-runtime::hub_v1<br/>scan<br/><small>routecodex-v3-runtime/src/hub_v1/operators/chat_process_resp/resp_chat_process_tool_markup.rs</small>"]
    c_30_v3_provider_tool_markup_relay_parser_bindings_3["v3-runtime::hub_v1<br/>govern_thinking<br/><small>routecodex-v3-runtime/src/hub_v1/operators/chat_process_resp/resp_chat_process_tool_markup.rs</small>"]
    c_30_v3_provider_tool_markup_relay_parser_bindings_5["v3-runtime::hub_v1<br/>run_json_response_hooks<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_relay_json_hooks.rs</small>"]
    c_30_v3_provider_tool_markup_relay_parser_bindings_6["v3-runtime::hub_v1<br/>V3HubRelaySerializedToolContext::from_registry<br/><small>routecodex-v3-runtime/src/hub_v1/resp_chat_process_03_governed.rs</small>"]
    c_30_v3_provider_tool_markup_relay_parser_bindings_7["v3-runtime::hub_v1<br/>project_json_response<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/openai_chat/openai_chat_relay_runtime.rs</small>"]
    c_30_v3_provider_tool_markup_relay_parser_bindings_8["v3-runtime::hub_v1<br/>govern_complete_chat_sse_with_context<br/><small>routecodex-v3-runtime/src/hub_v1/operators/chat_process_resp/resp_chat_process_complete_chat_sse.rs</small>"]
    c_30_v3_provider_tool_markup_relay_parser_bindings_9["v3-runtime::hub_v1<br/>harvest_chat_text<br/><small>routecodex-v3-runtime/src/hub_v1/operators/chat_process_resp/resp_chat_process_tool_markup.rs</small>"]
    c_30_v3_provider_tool_markup_relay_parser_bindings_10["v3-runtime::hub_v1<br/>govern_complete_chat_sse<br/><small>routecodex-v3-runtime/src/hub_v1/resp_chat_process_03_governed.rs</small>"]
  end
  c_30_v3_provider_tool_markup_relay_parser_bindings_0 -->|v3-tool-markup-relay-parser<br/>V3HubRespInbound02Normalized → V3HubRespChatProcess03Governed| c_30_v3_provider_tool_markup_relay_parser_bindings_1
  c_30_v3_provider_tool_markup_relay_parser_bindings_2 -->|v3-tool-markup-relay-harvest-parser<br/>V3HubRespInbound02Normalized → V3HubRespChatProcess03Governed| c_30_v3_provider_tool_markup_relay_parser_bindings_1
  c_30_v3_provider_tool_markup_relay_parser_bindings_3 -->|v3-tool-markup-relay-thinking-grammar<br/>V3HubRespInbound02Normalized → V3HubRespChatProcess03Governed| c_30_v3_provider_tool_markup_relay_parser_bindings_4
  c_30_v3_provider_tool_markup_relay_parser_bindings_5 -->|v3-tool-markup-relay-attempt-context<br/>V3HubRespInbound02Normalized → V3HubRespChatProcess03Governed| c_30_v3_provider_tool_markup_relay_parser_bindings_6
  c_30_v3_provider_tool_markup_relay_parser_bindings_7 -->|v3-tool-markup-chat-attempt-context<br/>V3HubRespInbound02Normalized → V3HubRespChatProcess03Governed| c_30_v3_provider_tool_markup_relay_parser_bindings_6
  c_30_v3_provider_tool_markup_relay_parser_bindings_8 -->|v3-tool-markup-chat-complete-sse-context<br/>V3HubRespInbound02Normalized → V3HubRespChatProcess03Governed| c_30_v3_provider_tool_markup_relay_parser_bindings_9
  c_30_v3_provider_tool_markup_relay_parser_bindings_10 -->|v3-tool-markup-chat-complete-sse-attempt-context<br/>V3HubRespInbound02Normalized → V3HubRespChatProcess03Governed| c_30_v3_provider_tool_markup_relay_parser_bindings_6
```

| Step | Node edge | Status | Caller | Callee | Owner |
| --- | --- | --- | --- | --- | --- |
| `v3-tool-markup-relay-parser` | `V3HubRespInbound02Normalized` → `V3HubRespChatProcess03Governed` | anchored | strip_v3_relay_control_marker_text<br/><small>routecodex-v3-runtime/src/hub_v1/resp_chat_process_03_governed.rs</small> | scan_tool_markup<br/><small>routecodex-v3-protocols/src/tool_markup/parser.rs</small> | `v3.anthropic_control_text_resp03` |
| `v3-tool-markup-relay-harvest-parser` | `V3HubRespInbound02Normalized` → `V3HubRespChatProcess03Governed` | anchored | scan<br/><small>routecodex-v3-runtime/src/hub_v1/operators/chat_process_resp/resp_chat_process_tool_markup.rs</small> | scan_tool_markup<br/><small>routecodex-v3-protocols/src/tool_markup/parser.rs</small> | `v3.anthropic_control_text_resp03` |
| `v3-tool-markup-relay-thinking-grammar` | `V3HubRespInbound02Normalized` → `V3HubRespChatProcess03Governed` | anchored | govern_thinking<br/><small>routecodex-v3-runtime/src/hub_v1/operators/chat_process_resp/resp_chat_process_tool_markup.rs</small> | project_v3_thinking_tag_text_with_tools<br/><small>routecodex-v3-runtime/src/shared_direct_thinking_compat.rs</small> | `v3.anthropic_control_text_resp03` |
| `v3-tool-markup-relay-attempt-context` | `V3HubRespInbound02Normalized` → `V3HubRespChatProcess03Governed` | anchored | run_json_response_hooks<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_relay_json_hooks.rs</small> | V3HubRelaySerializedToolContext::from_registry<br/><small>routecodex-v3-runtime/src/hub_v1/resp_chat_process_03_governed.rs</small> | `v3.anthropic_control_text_resp03` |
| `v3-tool-markup-chat-attempt-context` | `V3HubRespInbound02Normalized` → `V3HubRespChatProcess03Governed` | anchored | project_json_response<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/openai_chat/openai_chat_relay_runtime.rs</small> | V3HubRelaySerializedToolContext::from_registry<br/><small>routecodex-v3-runtime/src/hub_v1/resp_chat_process_03_governed.rs</small> | `v3.openai_chat_relay_runtime_integration` |
| `v3-tool-markup-chat-complete-sse-context` | `V3HubRespInbound02Normalized` → `V3HubRespChatProcess03Governed` | anchored | govern_complete_chat_sse_with_context<br/><small>routecodex-v3-runtime/src/hub_v1/operators/chat_process_resp/resp_chat_process_complete_chat_sse.rs</small> | harvest_chat_text<br/><small>routecodex-v3-runtime/src/hub_v1/operators/chat_process_resp/resp_chat_process_tool_markup.rs</small> | `v3.openai_chat_relay_runtime_integration` |
| `v3-tool-markup-chat-complete-sse-attempt-context` | `V3HubRespInbound02Normalized` → `V3HubRespChatProcess03Governed` | anchored | govern_complete_chat_sse<br/><small>routecodex-v3-runtime/src/hub_v1/resp_chat_process_03_governed.rs</small> | V3HubRelaySerializedToolContext::from_registry<br/><small>routecodex-v3-runtime/src/hub_v1/resp_chat_process_03_governed.rs</small> | `v3.openai_chat_relay_runtime_integration` |

## v3.protocol_conversion_field_parity.outbound_helper_bindings

Verification bindings for OpenAI, Anthropic, and Gemini outbound helper calls inside the existing Req07 to ProviderCompat06 adjacent codec edge; this chain does not add runtime nodes.

Owner feature: `v3.protocol_conversion_field_parity`

```mermaid
flowchart TD
  subgraph c_31_v3_protocol_conversion_field_parity_outbound_helper_bindings_m_v3_runtime__hub_v1["v3-runtime::hub_v1"]
    c_31_v3_protocol_conversion_field_parity_outbound_helper_bindings_0["v3-runtime::hub_v1<br/>apply_outbound_projection_transforms<br/><small>routecodex-v3-runtime/src/hub_v1/operators/outbound_format/request_outbound_format.rs</small>"]
    c_31_v3_protocol_conversion_field_parity_outbound_helper_bindings_1["v3-runtime::hub_v1<br/>project_openai_client_metadata_to_metadata<br/><small>routecodex-v3-runtime/src/hub_v1/operators/outbound_format/request_outbound_metadata.rs</small>"]
    c_31_v3_protocol_conversion_field_parity_outbound_helper_bindings_2["v3-runtime::hub_v1<br/>validate_openai_metadata<br/><small>routecodex-v3-runtime/src/hub_v1/operators/outbound_format/request_outbound_metadata.rs</small>"]
    c_31_v3_protocol_conversion_field_parity_outbound_helper_bindings_3["v3-runtime::hub_v1<br/>project_openai_chat_reasoning_summary_policy<br/><small>routecodex-v3-runtime/src/hub_v1/operators/outbound_format/request_outbound_metadata.rs</small>"]
    c_31_v3_protocol_conversion_field_parity_outbound_helper_bindings_4["v3-runtime::hub_v1<br/>normalize_openai_chat_messages_payload<br/><small>routecodex-v3-runtime/src/hub_v1/operators/outbound_format/request_outbound_format.rs</small>"]
    c_31_v3_protocol_conversion_field_parity_outbound_helper_bindings_5["v3-runtime::hub_v1<br/>project_openai_chat_provider_tools_with_drops<br/><small>routecodex-v3-runtime/src/hub_v1/operators/outbound_format/request_outbound_builtin_tool_projection.rs</small>"]
    c_31_v3_protocol_conversion_field_parity_outbound_helper_bindings_6["v3-runtime::hub_v1<br/>project_outbound_payload_for_selected_target_protocol<br/><small>routecodex-v3-runtime/src/hub_v1/operators/outbound_format/request_outbound_format.rs</small>"]
    c_31_v3_protocol_conversion_field_parity_outbound_helper_bindings_7["v3-runtime::hub_v1<br/>project_gemini_compatible_fields_for_selected_target<br/><small>routecodex-v3-runtime/src/hub_v1/operators/outbound_format/request_outbound_gemini.rs</small>"]
    c_31_v3_protocol_conversion_field_parity_outbound_helper_bindings_8["v3-runtime::hub_v1<br/>execute_v3_responses_relay_runtime_inner<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_relay_runtime_inner.rs</small>"]
    c_31_v3_protocol_conversion_field_parity_outbound_helper_bindings_9["v3-runtime::hub_v1<br/>project_v3_anthropic_message_as_responses_response_with_context<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/anthropic/anthropic_codec.rs</small>"]
  end
  c_31_v3_protocol_conversion_field_parity_outbound_helper_bindings_0 -->|v3-protocol-field-parity-openai-outbound-metadata-01<br/>V3HubReqOutbound07ProviderSemantic → ProviderReqCompat06ProviderCompat| c_31_v3_protocol_conversion_field_parity_outbound_helper_bindings_1
  c_31_v3_protocol_conversion_field_parity_outbound_helper_bindings_0 -->|v3-protocol-field-parity-openai-outbound-metadata-02<br/>V3HubReqOutbound07ProviderSemantic → ProviderReqCompat06ProviderCompat| c_31_v3_protocol_conversion_field_parity_outbound_helper_bindings_2
  c_31_v3_protocol_conversion_field_parity_outbound_helper_bindings_0 -->|v3-protocol-field-parity-openai-outbound-summary-01<br/>V3HubReqOutbound07ProviderSemantic → ProviderReqCompat06ProviderCompat| c_31_v3_protocol_conversion_field_parity_outbound_helper_bindings_3
  c_31_v3_protocol_conversion_field_parity_outbound_helper_bindings_4 -->|v3-protocol-field-parity-openai-outbound-tools-01<br/>V3HubReqOutbound07ProviderSemantic → ProviderReqCompat06ProviderCompat| c_31_v3_protocol_conversion_field_parity_outbound_helper_bindings_5
  c_31_v3_protocol_conversion_field_parity_outbound_helper_bindings_6 -->|v3-protocol-field-parity-gemini-outbound-01<br/>V3HubReqOutbound07ProviderSemantic → ProviderReqCompat06ProviderCompat| c_31_v3_protocol_conversion_field_parity_outbound_helper_bindings_7
  c_31_v3_protocol_conversion_field_parity_outbound_helper_bindings_8 -->|v3-protocol-field-parity-anthropic-response-context-01<br/>ProviderRespCompat02ProviderCompat → V3HubRespInbound02Normalized| c_31_v3_protocol_conversion_field_parity_outbound_helper_bindings_9
```

| Step | Node edge | Status | Caller | Callee | Owner |
| --- | --- | --- | --- | --- | --- |
| `v3-protocol-field-parity-openai-outbound-metadata-01` | `V3HubReqOutbound07ProviderSemantic` → `ProviderReqCompat06ProviderCompat` | anchored | apply_outbound_projection_transforms<br/><small>routecodex-v3-runtime/src/hub_v1/operators/outbound_format/request_outbound_format.rs</small> | project_openai_client_metadata_to_metadata<br/><small>routecodex-v3-runtime/src/hub_v1/operators/outbound_format/request_outbound_metadata.rs</small> | `v3.protocol_conversion_field_parity` |
| `v3-protocol-field-parity-openai-outbound-metadata-02` | `V3HubReqOutbound07ProviderSemantic` → `ProviderReqCompat06ProviderCompat` | anchored | apply_outbound_projection_transforms<br/><small>routecodex-v3-runtime/src/hub_v1/operators/outbound_format/request_outbound_format.rs</small> | validate_openai_metadata<br/><small>routecodex-v3-runtime/src/hub_v1/operators/outbound_format/request_outbound_metadata.rs</small> | `v3.protocol_conversion_field_parity` |
| `v3-protocol-field-parity-openai-outbound-summary-01` | `V3HubReqOutbound07ProviderSemantic` → `ProviderReqCompat06ProviderCompat` | anchored | apply_outbound_projection_transforms<br/><small>routecodex-v3-runtime/src/hub_v1/operators/outbound_format/request_outbound_format.rs</small> | project_openai_chat_reasoning_summary_policy<br/><small>routecodex-v3-runtime/src/hub_v1/operators/outbound_format/request_outbound_metadata.rs</small> | `v3.protocol_conversion_field_parity` |
| `v3-protocol-field-parity-openai-outbound-tools-01` | `V3HubReqOutbound07ProviderSemantic` → `ProviderReqCompat06ProviderCompat` | anchored | normalize_openai_chat_messages_payload<br/><small>routecodex-v3-runtime/src/hub_v1/operators/outbound_format/request_outbound_format.rs</small> | project_openai_chat_provider_tools_with_drops<br/><small>routecodex-v3-runtime/src/hub_v1/operators/outbound_format/request_outbound_builtin_tool_projection.rs</small> | `v3.protocol_conversion_field_parity` |
| `v3-protocol-field-parity-gemini-outbound-01` | `V3HubReqOutbound07ProviderSemantic` → `ProviderReqCompat06ProviderCompat` | anchored | project_outbound_payload_for_selected_target_protocol<br/><small>routecodex-v3-runtime/src/hub_v1/operators/outbound_format/request_outbound_format.rs</small> | project_gemini_compatible_fields_for_selected_target<br/><small>routecodex-v3-runtime/src/hub_v1/operators/outbound_format/request_outbound_gemini.rs</small> | `v3.protocol_conversion_field_parity` |
| `v3-protocol-field-parity-anthropic-response-context-01` | `ProviderRespCompat02ProviderCompat` → `V3HubRespInbound02Normalized` | anchored | execute_v3_responses_relay_runtime_inner<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_relay_runtime_inner.rs</small> | project_v3_anthropic_message_as_responses_response_with_context<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/anthropic/anthropic_codec.rs</small> | `v3.protocol_conversion_field_parity` |

## v3.hub_pipeline.v1.relay_request_source_slice

Relay request-side source slice. Req02 normalizes and Req04 governs request tool/history semantics; later fixed nodes remain the standard Hub v1 chain.

Owner feature: `v3.hub_relay_request_semantics`

```mermaid
flowchart TD
  subgraph c_32_v3_hub_pipeline_v1_relay_request_source_slice_m_v3_runtime__hub_v1["v3-runtime::hub_v1"]
    c_32_v3_hub_pipeline_v1_relay_request_source_slice_0["v3-runtime::hub_v1<br/>V3HubRelayRequestHooks::run<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_request.rs</small>"]
    c_32_v3_hub_pipeline_v1_relay_request_source_slice_1["v3-runtime::hub_v1<br/>build_v3_hub_req_inbound_02_result_from_v3_hub_req_inbound_01<br/><small>routecodex-v3-runtime/src/hub_v1/req_inbound_02_normalized.rs</small>"]
    c_32_v3_hub_pipeline_v1_relay_request_source_slice_2["v3-runtime::hub_v1<br/>V3HubRelayRequestHooks::run_from_normalized_with_events<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_request.rs</small>"]
    c_32_v3_hub_pipeline_v1_relay_request_source_slice_3["v3-runtime::hub_v1<br/>build_v3_hub_req_chat_process_04_from_v3_hub_req_inbound_02<br/><small>routecodex-v3-runtime/src/hub_v1/req_chat_process_04_governed.rs</small>"]
    c_32_v3_hub_pipeline_v1_relay_request_source_slice_4["v3-runtime::hub_v1<br/>build_v3_hub_req_execution_05_from_v3_hub_req_chat_process_04<br/><small>routecodex-v3-runtime/src/hub_v1/req_execution_05_planned.rs</small>"]
  end
  c_32_v3_hub_pipeline_v1_relay_request_source_slice_0 -->|v3-hub-relay-req-01<br/>V3HubReqInbound01ClientRaw → V3HubReqInbound02Normalized| c_32_v3_hub_pipeline_v1_relay_request_source_slice_1
  c_32_v3_hub_pipeline_v1_relay_request_source_slice_2 -->|v3-hub-relay-req-02<br/>V3HubReqInbound02Normalized → V3HubReqChatProcess04Governed| c_32_v3_hub_pipeline_v1_relay_request_source_slice_3
  c_32_v3_hub_pipeline_v1_relay_request_source_slice_2 -->|v3-hub-relay-req-03<br/>V3HubReqChatProcess04Governed → V3HubReqExecution05Planned| c_32_v3_hub_pipeline_v1_relay_request_source_slice_4
```

| Step | Node edge | Status | Caller | Callee | Owner |
| --- | --- | --- | --- | --- | --- |
| `v3-hub-relay-req-01` | `V3HubReqInbound01ClientRaw` → `V3HubReqInbound02Normalized` | anchored | V3HubRelayRequestHooks::run<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_request.rs</small> | build_v3_hub_req_inbound_02_result_from_v3_hub_req_inbound_01<br/><small>routecodex-v3-runtime/src/hub_v1/req_inbound_02_normalized.rs</small> | `v3.hub_relay_request_semantics` |
| `v3-hub-relay-req-02` | `V3HubReqInbound02Normalized` → `V3HubReqChatProcess04Governed` | anchored | V3HubRelayRequestHooks::run_from_normalized_with_events<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_request.rs</small> | build_v3_hub_req_chat_process_04_from_v3_hub_req_inbound_02<br/><small>routecodex-v3-runtime/src/hub_v1/req_chat_process_04_governed.rs</small> | `v3.hub_relay_request_semantics` |
| `v3-hub-relay-req-03` | `V3HubReqChatProcess04Governed` → `V3HubReqExecution05Planned` | anchored | V3HubRelayRequestHooks::run_from_normalized_with_events<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_request.rs</small> | build_v3_hub_req_execution_05_from_v3_hub_req_chat_process_04<br/><small>routecodex-v3-runtime/src/hub_v1/req_execution_05_planned.rs</small> | `v3.hub_relay_request_semantics` |

## v3.hub_pipeline.v1.response

Fixed Hub v1 response topology. Direct/Relay/JSON/SSE outcomes merge before the sole client projection and Server frame exit.

Owner feature: `v3.hub_pipeline_static_skeleton`
Manifest: `docs/architecture/manifests/v3.hub_pipeline.v1.response.mainline.yml`

```mermaid
flowchart TD
  subgraph c_33_v3_hub_pipeline_v1_response_m_v3_runtime__hub_v1["v3-runtime::hub_v1"]
    c_33_v3_hub_pipeline_v1_response_0["v3-runtime::hub_v1<br/>all_adjacent_builders_form_the_fixed_typed_topology<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/tests.rs</small>"]
    c_33_v3_hub_pipeline_v1_response_1["v3-runtime::hub_v1<br/>build_provider_resp_compat_02_from_v3_provider_resp_inbound_01<br/><small>routecodex-v3-runtime/src/hub_v1/provider_resp_compat_02_provider_compat.rs</small>"]
    c_33_v3_hub_pipeline_v1_response_2["v3-runtime::hub_v1<br/>build_v3_hub_resp_inbound_02_from_provider_resp_compat_02<br/><small>routecodex-v3-runtime/src/hub_v1/resp_inbound_02_normalized.rs</small>"]
    c_33_v3_hub_pipeline_v1_response_3["v3-runtime::hub_v1<br/>build_v3_hub_resp_chat_process_03_from_v3_hub_resp_inbound_02<br/><small>routecodex-v3-runtime/src/hub_v1/resp_chat_process_03_governed.rs</small>"]
    c_33_v3_hub_pipeline_v1_response_4["v3-runtime::hub_v1<br/>run_v3_relay_response_json_graph<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_runtime_core.rs</small>"]
    c_33_v3_hub_pipeline_v1_response_5["v3-runtime::hub_v1<br/>InverseProjectClientResponseOperator::new<br/><small>routecodex-v3-runtime/src/hub_v1/resp_outbound_05_client_semantic.rs</small>"]
    c_33_v3_hub_pipeline_v1_response_6["v3-runtime::hub_v1<br/>FrameCommittedClientResponseJsonOperator::new<br/><small>routecodex-v3-runtime/src/hub_v1/server_resp_outbound_06_client_frame.rs</small>"]
  end
  c_33_v3_hub_pipeline_v1_response_0 -->|v3-hub-resp-01<br/>V3ProviderRespInbound01Raw → ProviderRespCompat02ProviderCompat| c_33_v3_hub_pipeline_v1_response_1
  c_33_v3_hub_pipeline_v1_response_0 -->|v3-hub-resp-02<br/>ProviderRespCompat02ProviderCompat → V3HubRespInbound02Normalized| c_33_v3_hub_pipeline_v1_response_2
  c_33_v3_hub_pipeline_v1_response_0 -->|v3-hub-resp-03<br/>V3HubRespInbound02Normalized → V3HubRespChatProcess03Governed| c_33_v3_hub_pipeline_v1_response_3
  c_33_v3_hub_pipeline_v1_response_4 -->|v3-hub-resp-04<br/>V3HubRespChatProcess03Governed → V3HubRespOutbound05ClientSemantic| c_33_v3_hub_pipeline_v1_response_5
  c_33_v3_hub_pipeline_v1_response_4 -->|v3-hub-resp-05<br/>V3HubRespOutbound05ClientSemantic → V3ServerRespOutbound06ClientFrame| c_33_v3_hub_pipeline_v1_response_6
```

| Step | Node edge | Status | Caller | Callee | Owner |
| --- | --- | --- | --- | --- | --- |
| `v3-hub-resp-01` | `V3ProviderRespInbound01Raw` → `ProviderRespCompat02ProviderCompat` | anchored | all_adjacent_builders_form_the_fixed_typed_topology<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/tests.rs</small> | build_provider_resp_compat_02_from_v3_provider_resp_inbound_01<br/><small>routecodex-v3-runtime/src/hub_v1/provider_resp_compat_02_provider_compat.rs</small> | `v3.hub_pipeline_static_skeleton` |
| `v3-hub-resp-02` | `ProviderRespCompat02ProviderCompat` → `V3HubRespInbound02Normalized` | anchored | all_adjacent_builders_form_the_fixed_typed_topology<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/tests.rs</small> | build_v3_hub_resp_inbound_02_from_provider_resp_compat_02<br/><small>routecodex-v3-runtime/src/hub_v1/resp_inbound_02_normalized.rs</small> | `v3.hub_pipeline_static_skeleton` |
| `v3-hub-resp-03` | `V3HubRespInbound02Normalized` → `V3HubRespChatProcess03Governed` | anchored | all_adjacent_builders_form_the_fixed_typed_topology<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/tests.rs</small> | build_v3_hub_resp_chat_process_03_from_v3_hub_resp_inbound_02<br/><small>routecodex-v3-runtime/src/hub_v1/resp_chat_process_03_governed.rs</small> | `v3.hub_pipeline_static_skeleton` |
| `v3-hub-resp-04` | `V3HubRespChatProcess03Governed` → `V3HubRespOutbound05ClientSemantic` | anchored | run_v3_relay_response_json_graph<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_runtime_core.rs</small> | InverseProjectClientResponseOperator::new<br/><small>routecodex-v3-runtime/src/hub_v1/resp_outbound_05_client_semantic.rs</small> | `v3.hub_pipeline_static_skeleton` |
| `v3-hub-resp-05` | `V3HubRespOutbound05ClientSemantic` → `V3ServerRespOutbound06ClientFrame` | anchored | run_v3_relay_response_json_graph<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_runtime_core.rs</small> | FrameCommittedClientResponseJsonOperator::new<br/><small>routecodex-v3-runtime/src/hub_v1/server_resp_outbound_06_client_frame.rs</small> | `v3.hub_pipeline_static_skeleton` |

## v3.hub_pipeline.v1.relay_response_source_slice

Relay response-side source slice. Static callable response hooks implement Resp01->Resp03 only; Resp05/Server/SSE remain pass-through projection/transport.

Owner feature: `v3.hub_relay_response_semantics`

```mermaid
flowchart TD
  subgraph c_34_v3_hub_pipeline_v1_relay_response_source_slice_m_v3_runtime__hub_v1["v3-runtime::hub_v1"]
    c_34_v3_hub_pipeline_v1_relay_response_source_slice_0["v3-runtime::hub_v1<br/>normalize_v3_hub_relay_response<br/><small>routecodex-v3-runtime/src/hub_v1/resp_chat_process_03_governed.rs</small>"]
    c_34_v3_hub_pipeline_v1_relay_response_source_slice_1["v3-runtime::hub_v1<br/>build_provider_resp_compat_02_from_v3_provider_resp_inbound_01<br/><small>routecodex-v3-runtime/src/hub_v1/provider_resp_compat_02_provider_compat.rs</small>"]
    c_34_v3_hub_pipeline_v1_relay_response_source_slice_2["v3-runtime::hub_v1<br/>build_v3_hub_resp_inbound_02_from_provider_resp_compat_02<br/><small>routecodex-v3-runtime/src/hub_v1/resp_inbound_02_normalized.rs</small>"]
    c_34_v3_hub_pipeline_v1_relay_response_source_slice_3["v3-runtime::hub_v1<br/>V3HubRelayResponseHookRegistry::govern<br/><small>routecodex-v3-runtime/src/hub_v1/resp_chat_process_03_governed.rs</small>"]
    c_34_v3_hub_pipeline_v1_relay_response_source_slice_4["v3-runtime::hub_v1<br/>govern_v3_hub_relay_response<br/><small>routecodex-v3-runtime/src/hub_v1/resp_chat_process_03_governed.rs</small>"]
    c_34_v3_hub_pipeline_v1_relay_response_source_slice_5["v3-runtime::hub_v1<br/>run_v3_relay_response_json_graph<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_runtime_core.rs</small>"]
    c_34_v3_hub_pipeline_v1_relay_response_source_slice_6["v3-runtime::hub_v1<br/>InverseProjectClientResponseOperator::new<br/><small>routecodex-v3-runtime/src/hub_v1/resp_outbound_05_client_semantic.rs</small>"]
  end
  c_34_v3_hub_pipeline_v1_relay_response_source_slice_0 -->|v3-hub-relay-resp-01<br/>V3ProviderRespInbound01Raw → ProviderRespCompat02ProviderCompat| c_34_v3_hub_pipeline_v1_relay_response_source_slice_1
  c_34_v3_hub_pipeline_v1_relay_response_source_slice_0 -->|v3-hub-relay-resp-02<br/>ProviderRespCompat02ProviderCompat → V3HubRespInbound02Normalized| c_34_v3_hub_pipeline_v1_relay_response_source_slice_2
  c_34_v3_hub_pipeline_v1_relay_response_source_slice_3 -->|v3-hub-relay-resp-03<br/>V3HubRespInbound02Normalized → V3HubRespChatProcess03Governed| c_34_v3_hub_pipeline_v1_relay_response_source_slice_4
  c_34_v3_hub_pipeline_v1_relay_response_source_slice_5 -->|v3-hub-relay-resp-04<br/>V3HubRespChatProcess03Governed → V3HubRespOutbound05ClientSemantic| c_34_v3_hub_pipeline_v1_relay_response_source_slice_6
```

| Step | Node edge | Status | Caller | Callee | Owner |
| --- | --- | --- | --- | --- | --- |
| `v3-hub-relay-resp-01` | `V3ProviderRespInbound01Raw` → `ProviderRespCompat02ProviderCompat` | anchored | normalize_v3_hub_relay_response<br/><small>routecodex-v3-runtime/src/hub_v1/resp_chat_process_03_governed.rs</small> | build_provider_resp_compat_02_from_v3_provider_resp_inbound_01<br/><small>routecodex-v3-runtime/src/hub_v1/provider_resp_compat_02_provider_compat.rs</small> | `v3.hub_relay_response_semantics` |
| `v3-hub-relay-resp-02` | `ProviderRespCompat02ProviderCompat` → `V3HubRespInbound02Normalized` | anchored | normalize_v3_hub_relay_response<br/><small>routecodex-v3-runtime/src/hub_v1/resp_chat_process_03_governed.rs</small> | build_v3_hub_resp_inbound_02_from_provider_resp_compat_02<br/><small>routecodex-v3-runtime/src/hub_v1/resp_inbound_02_normalized.rs</small> | `v3.hub_relay_response_semantics` |
| `v3-hub-relay-resp-03` | `V3HubRespInbound02Normalized` → `V3HubRespChatProcess03Governed` | anchored | V3HubRelayResponseHookRegistry::govern<br/><small>routecodex-v3-runtime/src/hub_v1/resp_chat_process_03_governed.rs</small> | govern_v3_hub_relay_response<br/><small>routecodex-v3-runtime/src/hub_v1/resp_chat_process_03_governed.rs</small> | `v3.hub_relay_response_semantics` |
| `v3-hub-relay-resp-04` | `V3HubRespChatProcess03Governed` → `V3HubRespOutbound05ClientSemantic` | anchored | run_v3_relay_response_json_graph<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_runtime_core.rs</small> | InverseProjectClientResponseOperator::new<br/><small>routecodex-v3-runtime/src/hub_v1/resp_outbound_05_client_semantic.rs</small> | `v3.hub_relay_response_semantics` |

## v3.protocol.anthropic.characterization

Characterization-only Anthropic request/response codec evidence. These edges do not register Hub hooks or create a second runtime lifecycle.

Owner feature: `v3.protocol_anthropic_codec_characterization`

```mermaid
flowchart TD
  subgraph c_35_v3_protocol_anthropic_characterization_m_v3_runtime["v3-runtime"]
    c_35_v3_protocol_anthropic_characterization_0["v3-runtime<br/>request_characterization_preserves_anthropic_json_tool_result_and_reasoning_shape<br/><small>routecodex-v3-runtime/tests/hub_anthropic_codec_characterization.rs</small>"]
    c_35_v3_protocol_anthropic_characterization_2["v3-runtime<br/>anthropic_image_source_url_maps_only_to_chat_image_url_url<br/><small>routecodex-v3-runtime/tests/hub_anthropic_codec_characterization.rs</small>"]
    c_35_v3_protocol_anthropic_characterization_5["v3-runtime<br/>sse_characterization_preserves_individual_reasoning_and_tool_events_without_materialization<br/><small>routecodex-v3-runtime/tests/hub_anthropic_codec_characterization.rs</small>"]
  end
  subgraph c_35_v3_protocol_anthropic_characterization_m_v3_runtime__hub_v1["v3-runtime::hub_v1"]
    c_35_v3_protocol_anthropic_characterization_1["v3-runtime::hub_v1<br/>characterize_v3_anthropic_client_input_to_hub_semantic<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/anthropic/anthropic_codec.rs</small>"]
    c_35_v3_protocol_anthropic_characterization_3["v3-runtime::hub_v1<br/>collect_v3_anthropic_request_shape_branch_semantics<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/anthropic/anthropic_codec.rs</small>"]
    c_35_v3_protocol_anthropic_characterization_4["v3-runtime::hub_v1<br/>characterize_v3_anthropic_hub_semantic_to_provider_wire<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/anthropic/anthropic_codec.rs</small>"]
    c_35_v3_protocol_anthropic_characterization_6["v3-runtime::hub_v1<br/>characterize_v3_anthropic_provider_raw_to_hub_response_semantic<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/anthropic/anthropic_codec.rs</small>"]
    c_35_v3_protocol_anthropic_characterization_7["v3-runtime::hub_v1<br/>characterize_v3_anthropic_hub_response_semantic_to_client_projection<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/anthropic/anthropic_codec.rs</small>"]
  end
  c_35_v3_protocol_anthropic_characterization_0 -->|v3-protocol-anthropic-01<br/>V3AnthropicClientInput01Raw → V3AnthropicHubRequest02Semantic| c_35_v3_protocol_anthropic_characterization_1
  c_35_v3_protocol_anthropic_characterization_2 -->|v3-protocol-anthropic-shape-branch-01<br/>V3AnthropicClientInput01Raw → V3AnthropicHubRequest02Semantic| c_35_v3_protocol_anthropic_characterization_3
  c_35_v3_protocol_anthropic_characterization_0 -->|v3-protocol-anthropic-02<br/>V3AnthropicHubRequest02Semantic → V3AnthropicProviderWire03Payload| c_35_v3_protocol_anthropic_characterization_4
  c_35_v3_protocol_anthropic_characterization_5 -->|v3-protocol-anthropic-03<br/>V3AnthropicProviderRaw04Response → V3AnthropicHubResponse05Semantic| c_35_v3_protocol_anthropic_characterization_6
  c_35_v3_protocol_anthropic_characterization_5 -->|v3-protocol-anthropic-04<br/>V3AnthropicHubResponse05Semantic → V3AnthropicClientProjection06Semantic| c_35_v3_protocol_anthropic_characterization_7
```

| Step | Node edge | Status | Caller | Callee | Owner |
| --- | --- | --- | --- | --- | --- |
| `v3-protocol-anthropic-01` | `V3AnthropicClientInput01Raw` → `V3AnthropicHubRequest02Semantic` | anchored | request_characterization_preserves_anthropic_json_tool_result_and_reasoning_shape<br/><small>routecodex-v3-runtime/tests/hub_anthropic_codec_characterization.rs</small> | characterize_v3_anthropic_client_input_to_hub_semantic<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/anthropic/anthropic_codec.rs</small> | `v3.protocol_anthropic_codec_characterization` |
| `v3-protocol-anthropic-shape-branch-01` | `V3AnthropicClientInput01Raw` → `V3AnthropicHubRequest02Semantic` | anchored | anthropic_image_source_url_maps_only_to_chat_image_url_url<br/><small>routecodex-v3-runtime/tests/hub_anthropic_codec_characterization.rs</small> | collect_v3_anthropic_request_shape_branch_semantics<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/anthropic/anthropic_codec.rs</small> | `v3.protocol_anthropic_codec_characterization` |
| `v3-protocol-anthropic-02` | `V3AnthropicHubRequest02Semantic` → `V3AnthropicProviderWire03Payload` | anchored | request_characterization_preserves_anthropic_json_tool_result_and_reasoning_shape<br/><small>routecodex-v3-runtime/tests/hub_anthropic_codec_characterization.rs</small> | characterize_v3_anthropic_hub_semantic_to_provider_wire<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/anthropic/anthropic_codec.rs</small> | `v3.protocol_anthropic_codec_characterization` |
| `v3-protocol-anthropic-03` | `V3AnthropicProviderRaw04Response` → `V3AnthropicHubResponse05Semantic` | anchored | sse_characterization_preserves_individual_reasoning_and_tool_events_without_materialization<br/><small>routecodex-v3-runtime/tests/hub_anthropic_codec_characterization.rs</small> | characterize_v3_anthropic_provider_raw_to_hub_response_semantic<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/anthropic/anthropic_codec.rs</small> | `v3.protocol_anthropic_codec_characterization` |
| `v3-protocol-anthropic-04` | `V3AnthropicHubResponse05Semantic` → `V3AnthropicClientProjection06Semantic` | anchored | sse_characterization_preserves_individual_reasoning_and_tool_events_without_materialization<br/><small>routecodex-v3-runtime/tests/hub_anthropic_codec_characterization.rs</small> | characterize_v3_anthropic_hub_response_semantic_to_client_projection<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/anthropic/anthropic_codec.rs</small> | `v3.protocol_anthropic_codec_characterization` |

## v3.protocol.openai_chat.characterization

Characterization-only native OpenAI Chat JSON/event codec evidence; no hook or runtime edge.

Owner feature: `v3.protocol_openai_chat_codec_characterization`

```mermaid
flowchart TD
  subgraph c_36_v3_protocol_openai_chat_characterization_m_v3_runtime["v3-runtime"]
    c_36_v3_protocol_openai_chat_characterization_0["v3-runtime<br/>request_preserves_messages_multiple_tool_calls_and_matching_results<br/><small>routecodex-v3-runtime/tests/hub_openai_chat_codec_characterization.rs</small>"]
    c_36_v3_protocol_openai_chat_characterization_3["v3-runtime<br/>sse_characterization_preserves_individual_delta_events_without_materialization<br/><small>routecodex-v3-runtime/tests/hub_openai_chat_codec_characterization.rs</small>"]
  end
  subgraph c_36_v3_protocol_openai_chat_characterization_m_v3_runtime__hub_v1["v3-runtime::hub_v1"]
    c_36_v3_protocol_openai_chat_characterization_1["v3-runtime::hub_v1<br/>characterize_v3_openai_chat_client_input_to_hub_semantic<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/openai_chat/openai_chat_codec.rs</small>"]
    c_36_v3_protocol_openai_chat_characterization_2["v3-runtime::hub_v1<br/>characterize_v3_openai_chat_hub_semantic_to_provider_wire<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/openai_chat/openai_chat_codec.rs</small>"]
    c_36_v3_protocol_openai_chat_characterization_4["v3-runtime::hub_v1<br/>characterize_v3_openai_chat_provider_raw_to_hub_response_semantic<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/openai_chat/openai_chat_codec.rs</small>"]
    c_36_v3_protocol_openai_chat_characterization_5["v3-runtime::hub_v1<br/>characterize_v3_openai_chat_hub_response_semantic_to_client_projection<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/openai_chat/openai_chat_codec.rs</small>"]
  end
  c_36_v3_protocol_openai_chat_characterization_0 -->|v3-protocol-openai-chat-01<br/>V3OpenAiChatClientInput01Raw → V3OpenAiChatHubRequest02Semantic| c_36_v3_protocol_openai_chat_characterization_1
  c_36_v3_protocol_openai_chat_characterization_0 -->|v3-protocol-openai-chat-02<br/>V3OpenAiChatHubRequest02Semantic → V3OpenAiChatProviderWire03Payload| c_36_v3_protocol_openai_chat_characterization_2
  c_36_v3_protocol_openai_chat_characterization_3 -->|v3-protocol-openai-chat-03<br/>V3OpenAiChatProviderRaw04Response → V3OpenAiChatHubResponse05Semantic| c_36_v3_protocol_openai_chat_characterization_4
  c_36_v3_protocol_openai_chat_characterization_3 -->|v3-protocol-openai-chat-04<br/>V3OpenAiChatHubResponse05Semantic → V3OpenAiChatClientProjection06Semantic| c_36_v3_protocol_openai_chat_characterization_5
```

| Step | Node edge | Status | Caller | Callee | Owner |
| --- | --- | --- | --- | --- | --- |
| `v3-protocol-openai-chat-01` | `V3OpenAiChatClientInput01Raw` → `V3OpenAiChatHubRequest02Semantic` | anchored | request_preserves_messages_multiple_tool_calls_and_matching_results<br/><small>routecodex-v3-runtime/tests/hub_openai_chat_codec_characterization.rs</small> | characterize_v3_openai_chat_client_input_to_hub_semantic<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/openai_chat/openai_chat_codec.rs</small> | `v3.protocol_openai_chat_codec_characterization` |
| `v3-protocol-openai-chat-02` | `V3OpenAiChatHubRequest02Semantic` → `V3OpenAiChatProviderWire03Payload` | anchored | request_preserves_messages_multiple_tool_calls_and_matching_results<br/><small>routecodex-v3-runtime/tests/hub_openai_chat_codec_characterization.rs</small> | characterize_v3_openai_chat_hub_semantic_to_provider_wire<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/openai_chat/openai_chat_codec.rs</small> | `v3.protocol_openai_chat_codec_characterization` |
| `v3-protocol-openai-chat-03` | `V3OpenAiChatProviderRaw04Response` → `V3OpenAiChatHubResponse05Semantic` | anchored | sse_characterization_preserves_individual_delta_events_without_materialization<br/><small>routecodex-v3-runtime/tests/hub_openai_chat_codec_characterization.rs</small> | characterize_v3_openai_chat_provider_raw_to_hub_response_semantic<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/openai_chat/openai_chat_codec.rs</small> | `v3.protocol_openai_chat_codec_characterization` |
| `v3-protocol-openai-chat-04` | `V3OpenAiChatHubResponse05Semantic` → `V3OpenAiChatClientProjection06Semantic` | anchored | sse_characterization_preserves_individual_delta_events_without_materialization<br/><small>routecodex-v3-runtime/tests/hub_openai_chat_codec_characterization.rs</small> | characterize_v3_openai_chat_hub_response_semantic_to_client_projection<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/openai_chat/openai_chat_codec.rs</small> | `v3.protocol_openai_chat_codec_characterization` |

## v3.protocol.gemini.characterization

Characterization-only native Gemini JSON/event codec evidence; no hook, Server endpoint implementation, or runtime edge.

Owner feature: `v3.protocol_gemini_codec_characterization`

```mermaid
flowchart TD
  subgraph c_37_v3_protocol_gemini_characterization_m_v3_runtime["v3-runtime"]
    c_37_v3_protocol_gemini_characterization_0["v3-runtime<br/>request_preserves_contents_tools_and_function_response_pairs<br/><small>routecodex-v3-runtime/tests/hub_gemini_codec_characterization.rs</small>"]
    c_37_v3_protocol_gemini_characterization_2["v3-runtime<br/>gemini_inline_data_maps_to_chat_inline_media_data<br/><small>routecodex-v3-runtime/tests/hub_gemini_codec_characterization.rs</small>"]
    c_37_v3_protocol_gemini_characterization_4["v3-runtime<br/>gemini_tool_config_mode_maps_to_chat_tool_choice_policy<br/><small>routecodex-v3-runtime/tests/hub_gemini_codec_characterization.rs</small>"]
    c_37_v3_protocol_gemini_characterization_6["v3-runtime<br/>gemini_thinking_config_include_thoughts_maps_to_reasoning_visibility_request<br/><small>routecodex-v3-runtime/tests/hub_gemini_codec_characterization.rs</small>"]
    c_37_v3_protocol_gemini_characterization_8["v3-runtime<br/>gemini_generation_config_frequency_penalty_maps_to_chat_frequency_penalty<br/><small>routecodex-v3-runtime/tests/hub_gemini_codec_characterization.rs</small>"]
    c_37_v3_protocol_gemini_characterization_11["v3-runtime<br/>sse_characterization_preserves_individual_candidate_events_without_materialization<br/><small>routecodex-v3-runtime/tests/hub_gemini_codec_characterization.rs</small>"]
  end
  subgraph c_37_v3_protocol_gemini_characterization_m_v3_runtime__hub_v1["v3-runtime::hub_v1"]
    c_37_v3_protocol_gemini_characterization_1["v3-runtime::hub_v1<br/>characterize_v3_gemini_client_input_to_hub_semantic<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/gemini/gemini_codec.rs</small>"]
    c_37_v3_protocol_gemini_characterization_3["v3-runtime::hub_v1<br/>collect_v3_gemini_request_shape_branch_semantics<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/gemini/gemini_codec.rs</small>"]
    c_37_v3_protocol_gemini_characterization_5["v3-runtime::hub_v1<br/>collect_v3_gemini_request_tool_config_semantics<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/gemini/gemini_codec.rs</small>"]
    c_37_v3_protocol_gemini_characterization_7["v3-runtime::hub_v1<br/>collect_v3_gemini_request_thinking_config_semantics<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/gemini/gemini_codec.rs</small>"]
    c_37_v3_protocol_gemini_characterization_9["v3-runtime::hub_v1<br/>collect_v3_gemini_request_generation_config_scalar_semantics<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/gemini/gemini_codec.rs</small>"]
    c_37_v3_protocol_gemini_characterization_10["v3-runtime::hub_v1<br/>characterize_v3_gemini_hub_semantic_to_provider_wire<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/gemini/gemini_codec.rs</small>"]
    c_37_v3_protocol_gemini_characterization_12["v3-runtime::hub_v1<br/>characterize_v3_gemini_provider_raw_to_hub_response_semantic<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/gemini/gemini_codec.rs</small>"]
    c_37_v3_protocol_gemini_characterization_13["v3-runtime::hub_v1<br/>characterize_v3_gemini_hub_response_semantic_to_client_projection<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/gemini/gemini_codec.rs</small>"]
  end
  c_37_v3_protocol_gemini_characterization_0 -->|v3-protocol-gemini-01<br/>V3GeminiClientInput01Raw → V3GeminiHubRequest02Semantic| c_37_v3_protocol_gemini_characterization_1
  c_37_v3_protocol_gemini_characterization_2 -->|v3-protocol-gemini-shape-branch-01<br/>V3GeminiClientInput01Raw → V3GeminiHubRequest02Semantic| c_37_v3_protocol_gemini_characterization_3
  c_37_v3_protocol_gemini_characterization_4 -->|v3-protocol-gemini-tool-config-01<br/>V3GeminiClientInput01Raw → V3GeminiHubRequest02Semantic| c_37_v3_protocol_gemini_characterization_5
  c_37_v3_protocol_gemini_characterization_6 -->|v3-protocol-gemini-thinking-config-01<br/>V3GeminiClientInput01Raw → V3GeminiHubRequest02Semantic| c_37_v3_protocol_gemini_characterization_7
  c_37_v3_protocol_gemini_characterization_8 -->|v3-protocol-gemini-generation-config-scalar-01<br/>V3GeminiClientInput01Raw → V3GeminiHubRequest02Semantic| c_37_v3_protocol_gemini_characterization_9
  c_37_v3_protocol_gemini_characterization_0 -->|v3-protocol-gemini-02<br/>V3GeminiHubRequest02Semantic → V3GeminiProviderWire03Payload| c_37_v3_protocol_gemini_characterization_10
  c_37_v3_protocol_gemini_characterization_11 -->|v3-protocol-gemini-03<br/>V3GeminiProviderRaw04Response → V3GeminiHubResponse05Semantic| c_37_v3_protocol_gemini_characterization_12
  c_37_v3_protocol_gemini_characterization_11 -->|v3-protocol-gemini-04<br/>V3GeminiHubResponse05Semantic → V3GeminiClientProjection06Semantic| c_37_v3_protocol_gemini_characterization_13
```

| Step | Node edge | Status | Caller | Callee | Owner |
| --- | --- | --- | --- | --- | --- |
| `v3-protocol-gemini-01` | `V3GeminiClientInput01Raw` → `V3GeminiHubRequest02Semantic` | anchored | request_preserves_contents_tools_and_function_response_pairs<br/><small>routecodex-v3-runtime/tests/hub_gemini_codec_characterization.rs</small> | characterize_v3_gemini_client_input_to_hub_semantic<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/gemini/gemini_codec.rs</small> | `v3.protocol_gemini_codec_characterization` |
| `v3-protocol-gemini-shape-branch-01` | `V3GeminiClientInput01Raw` → `V3GeminiHubRequest02Semantic` | anchored | gemini_inline_data_maps_to_chat_inline_media_data<br/><small>routecodex-v3-runtime/tests/hub_gemini_codec_characterization.rs</small> | collect_v3_gemini_request_shape_branch_semantics<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/gemini/gemini_codec.rs</small> | `v3.protocol_gemini_codec_characterization` |
| `v3-protocol-gemini-tool-config-01` | `V3GeminiClientInput01Raw` → `V3GeminiHubRequest02Semantic` | anchored | gemini_tool_config_mode_maps_to_chat_tool_choice_policy<br/><small>routecodex-v3-runtime/tests/hub_gemini_codec_characterization.rs</small> | collect_v3_gemini_request_tool_config_semantics<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/gemini/gemini_codec.rs</small> | `v3.protocol_gemini_codec_characterization` |
| `v3-protocol-gemini-thinking-config-01` | `V3GeminiClientInput01Raw` → `V3GeminiHubRequest02Semantic` | anchored | gemini_thinking_config_include_thoughts_maps_to_reasoning_visibility_request<br/><small>routecodex-v3-runtime/tests/hub_gemini_codec_characterization.rs</small> | collect_v3_gemini_request_thinking_config_semantics<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/gemini/gemini_codec.rs</small> | `v3.protocol_gemini_codec_characterization` |
| `v3-protocol-gemini-generation-config-scalar-01` | `V3GeminiClientInput01Raw` → `V3GeminiHubRequest02Semantic` | anchored | gemini_generation_config_frequency_penalty_maps_to_chat_frequency_penalty<br/><small>routecodex-v3-runtime/tests/hub_gemini_codec_characterization.rs</small> | collect_v3_gemini_request_generation_config_scalar_semantics<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/gemini/gemini_codec.rs</small> | `v3.protocol_gemini_codec_characterization` |
| `v3-protocol-gemini-02` | `V3GeminiHubRequest02Semantic` → `V3GeminiProviderWire03Payload` | anchored | request_preserves_contents_tools_and_function_response_pairs<br/><small>routecodex-v3-runtime/tests/hub_gemini_codec_characterization.rs</small> | characterize_v3_gemini_hub_semantic_to_provider_wire<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/gemini/gemini_codec.rs</small> | `v3.protocol_gemini_codec_characterization` |
| `v3-protocol-gemini-03` | `V3GeminiProviderRaw04Response` → `V3GeminiHubResponse05Semantic` | anchored | sse_characterization_preserves_individual_candidate_events_without_materialization<br/><small>routecodex-v3-runtime/tests/hub_gemini_codec_characterization.rs</small> | characterize_v3_gemini_provider_raw_to_hub_response_semantic<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/gemini/gemini_codec.rs</small> | `v3.protocol_gemini_codec_characterization` |
| `v3-protocol-gemini-04` | `V3GeminiHubResponse05Semantic` → `V3GeminiClientProjection06Semantic` | anchored | sse_characterization_preserves_individual_candidate_events_without_materialization<br/><small>routecodex-v3-runtime/tests/hub_gemini_codec_characterization.rs</small> | characterize_v3_gemini_hub_response_semantic_to_client_projection<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/gemini/gemini_codec.rs</small> | `v3.protocol_gemini_codec_characterization` |

## v3.hub_pipeline.v1.relay_payload_copy_runtime_probes

Test-only probes bind copy-budget observations to existing Relay nodes without adding a runtime edge or second truth.

Owner feature: `v3.hub_relay_payload_copy_runtime_probes`

```mermaid
flowchart TD
  subgraph c_38_v3_hub_pipeline_v1_relay_payload_copy_runtime_probes_m_v3_runtime["v3-runtime"]
    c_38_v3_hub_pipeline_v1_relay_payload_copy_runtime_probes_0["v3-runtime<br/>relay_json_moves_one_business_payload_through_req04<br/><small>routecodex-v3-runtime/tests/hub_relay_payload_copy_runtime_probes.rs</small>"]
    c_38_v3_hub_pipeline_v1_relay_payload_copy_runtime_probes_2["v3-runtime<br/>relay_sse_keeps_one_canonical_payload_without_materializing_stream<br/><small>routecodex-v3-runtime/tests/hub_relay_payload_copy_runtime_probes.rs</small>"]
  end
  subgraph c_38_v3_hub_pipeline_v1_relay_payload_copy_runtime_probes_m_v3_runtime__hub_v1["v3-runtime::hub_v1"]
    c_38_v3_hub_pipeline_v1_relay_payload_copy_runtime_probes_1["v3-runtime::hub_v1<br/>V3HubRelayRequestHooks::run<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_request.rs</small>"]
    c_38_v3_hub_pipeline_v1_relay_payload_copy_runtime_probes_3["v3-runtime::hub_v1<br/>V3HubRelayResponseHookRegistry::normalize<br/><small>routecodex-v3-runtime/src/hub_v1/resp_chat_process_03_governed.rs</small>"]
    c_38_v3_hub_pipeline_v1_relay_payload_copy_runtime_probes_4["v3-runtime::hub_v1<br/>build_v3_hub_req_chat_process_04_from_v3_hub_req_inbound_02<br/><small>routecodex-v3-runtime/src/hub_v1/req_chat_process_04_governed.rs</small>"]
  end
  c_38_v3_hub_pipeline_v1_relay_payload_copy_runtime_probes_0 -->|v3-hub-relay-copy-probe-01<br/>V3HubReqInbound01ClientRaw → V3HubReqInbound02Normalized| c_38_v3_hub_pipeline_v1_relay_payload_copy_runtime_probes_1
  c_38_v3_hub_pipeline_v1_relay_payload_copy_runtime_probes_2 -->|v3-hub-relay-copy-probe-02<br/>V3ProviderRespInbound01Raw → ProviderRespCompat02ProviderCompat| c_38_v3_hub_pipeline_v1_relay_payload_copy_runtime_probes_3
  c_38_v3_hub_pipeline_v1_relay_payload_copy_runtime_probes_2 -->|v3-hub-relay-copy-probe-03<br/>ProviderRespCompat02ProviderCompat → V3HubRespInbound02Normalized| c_38_v3_hub_pipeline_v1_relay_payload_copy_runtime_probes_3
  c_38_v3_hub_pipeline_v1_relay_payload_copy_runtime_probes_0 -->|v3-hub-relay-copy-probe-04<br/>V3HubReqInbound02Normalized → V3HubReqChatProcess04Governed| c_38_v3_hub_pipeline_v1_relay_payload_copy_runtime_probes_4
```

| Step | Node edge | Status | Caller | Callee | Owner |
| --- | --- | --- | --- | --- | --- |
| `v3-hub-relay-copy-probe-01` | `V3HubReqInbound01ClientRaw` → `V3HubReqInbound02Normalized` | anchored | relay_json_moves_one_business_payload_through_req04<br/><small>routecodex-v3-runtime/tests/hub_relay_payload_copy_runtime_probes.rs</small> | V3HubRelayRequestHooks::run<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_request.rs</small> | `v3.hub_relay_payload_copy_runtime_probes` |
| `v3-hub-relay-copy-probe-02` | `V3ProviderRespInbound01Raw` → `ProviderRespCompat02ProviderCompat` | anchored | relay_sse_keeps_one_canonical_payload_without_materializing_stream<br/><small>routecodex-v3-runtime/tests/hub_relay_payload_copy_runtime_probes.rs</small> | V3HubRelayResponseHookRegistry::normalize<br/><small>routecodex-v3-runtime/src/hub_v1/resp_chat_process_03_governed.rs</small> | `v3.hub_relay_payload_copy_runtime_probes` |
| `v3-hub-relay-copy-probe-03` | `ProviderRespCompat02ProviderCompat` → `V3HubRespInbound02Normalized` | anchored | relay_sse_keeps_one_canonical_payload_without_materializing_stream<br/><small>routecodex-v3-runtime/tests/hub_relay_payload_copy_runtime_probes.rs</small> | V3HubRelayResponseHookRegistry::normalize<br/><small>routecodex-v3-runtime/src/hub_v1/resp_chat_process_03_governed.rs</small> | `v3.hub_relay_payload_copy_runtime_probes` |
| `v3-hub-relay-copy-probe-04` | `V3HubReqInbound02Normalized` → `V3HubReqChatProcess04Governed` | anchored | relay_json_moves_one_business_payload_through_req04<br/><small>routecodex-v3-runtime/tests/hub_relay_payload_copy_runtime_probes.rs</small> | build_v3_hub_req_chat_process_04_from_v3_hub_req_inbound_02<br/><small>routecodex-v3-runtime/src/hub_v1/req_chat_process_04_governed.rs</small> | `v3.hub_relay_payload_copy_runtime_probes` |

## v3.server.startup

Atomic multi-listener startup plus strict HTTP boundary; valid business requests enter Runtime and invalid input enters the global typed Error chain before Runtime.

Owner feature: `v3.foundation_p0_p2`

```mermaid
flowchart TD
  subgraph c_39_v3_server_startup_m_v3_debug["v3-debug"]
    c_39_v3_server_startup_6["v3-debug<br/>register_v3_debug_01_pending_endpoint_event<br/><small>routecodex-v3-debug/src/lib.rs</small>"]
  end
  subgraph c_39_v3_server_startup_m_v3_error["v3-error"]
    c_39_v3_server_startup_7["v3-error<br/>project_v3_pending_endpoint_error<br/><small>routecodex-v3-error/src/lib.rs</small>"]
  end
  subgraph c_39_v3_server_startup_m_v3_runtime["v3-runtime"]
    c_39_v3_server_startup_5["v3-runtime<br/>project_v3_http_boundary_error_via_sdk<br/><small>routecodex-v3-runtime/src/foundation.rs</small>"]
  end
  subgraph c_39_v3_server_startup_m_v3_server["v3-server"]
    c_39_v3_server_startup_0["v3-server<br/>spawn_v3_server_aggregate<br/><small>routecodex-v3-server/src/lib.rs</small>"]
    c_39_v3_server_startup_1["v3-server<br/>build_v3_server_startup_01_listener_set_from_config_05<br/><small>routecodex-v3-server/src/lib.rs</small>"]
    c_39_v3_server_startup_2["v3-server<br/>pending_endpoint<br/><small>routecodex-v3-server/src/endpoint_handlers.rs</small>"]
    c_39_v3_server_startup_3["v3-server<br/>build_v3_server_03_http_request_raw<br/><small>routecodex-v3-server/src/lib.rs</small>"]
    c_39_v3_server_startup_4["v3-server<br/>project_http_input_error<br/><small>routecodex-v3-server/src/frame_builders.rs</small>"]
    c_39_v3_server_startup_8["v3-server<br/>responses_direct_output_response_with_console_for_protocol<br/><small>routecodex-v3-server/src/frame_builders.rs</small>"]
    c_39_v3_server_startup_9["v3-server<br/>model_no_response_output<br/><small>routecodex-v3-server/src/frame_builders.rs</small>"]
    c_39_v3_server_startup_10["v3-server<br/>commit_model_transport_outcome<br/><small>routecodex-v3-server/src/frame_builders.rs</small>"]
    c_39_v3_server_startup_11["v3-server<br/>model_transport_break_response<br/><small>routecodex-v3-server/src/frame_builders.rs</small>"]
    c_39_v3_server_startup_12["v3-server<br/>serve_v3_front_http_connection<br/><small>routecodex-v3-server/src/restart_handoff.rs</small>"]
  end
  subgraph c_39_v3_server_startup_m_v3_vendor["v3/vendor"]
    c_39_v3_server_startup_13["v3/vendor<br/>automatic_error_responses<br/><small>v3/vendor/hyper/src/server/conn/http1.rs</small>"]
    c_39_v3_server_startup_14["v3/vendor<br/>serve_connection<br/><small>v3/vendor/hyper/src/server/conn/http1.rs</small>"]
    c_39_v3_server_startup_15["v3/vendor<br/>set_automatic_error_responses<br/><small>v3/vendor/hyper/src/proto/h1/conn.rs</small>"]
  end
  c_39_v3_server_startup_0 -->|v3-srv-01<br/>V3Config05ManifestPublished → V3ServerStartup01ListenerSetPreflight| c_39_v3_server_startup_1
  c_39_v3_server_startup_2 -->|v3-srv-02<br/>V3ServerStartup01ListenerSetPreflight → V3Server03HttpRequestRaw| c_39_v3_server_startup_3
  c_39_v3_server_startup_4 -->|v3-srv-http-error-01<br/>V3Server03HttpRequestRaw → V3Error01SourceRaised| c_39_v3_server_startup_5
  c_39_v3_server_startup_2 -->|v3-srv-03<br/>V3Server03HttpRequestRaw → V3Debug01NodeEventRegistered| c_39_v3_server_startup_6
  c_39_v3_server_startup_2 -->|v3-srv-04<br/>V3Debug01NodeEventRegistered → V3Error06ClientProjected| c_39_v3_server_startup_7
  c_39_v3_server_startup_8 -->|v3-srv-05<br/>V3Error06ClientProjected → V3ModelClientNoResponse| c_39_v3_server_startup_9
  c_39_v3_server_startup_10 -->|v3-srv-06<br/>V3ModelClientNoResponse → V3FrontTransportCloseoutState| c_39_v3_server_startup_11
  c_39_v3_server_startup_12 -->|v3-srv-07<br/>V3ServerHttpFramingPolicy → HyperHttp1ParserPolicy| c_39_v3_server_startup_13
  c_39_v3_server_startup_14 -->|v3-srv-08<br/>HyperHttp1ParserPolicy → HyperConnectionParserPolicy| c_39_v3_server_startup_15
```

| Step | Node edge | Status | Caller | Callee | Owner |
| --- | --- | --- | --- | --- | --- |
| `v3-srv-01` | `V3Config05ManifestPublished` → `V3ServerStartup01ListenerSetPreflight` | anchored | spawn_v3_server_aggregate<br/><small>routecodex-v3-server/src/lib.rs</small> | build_v3_server_startup_01_listener_set_from_config_05<br/><small>routecodex-v3-server/src/lib.rs</small> | `v3.foundation_p0_p2` |
| `v3-srv-02` | `V3ServerStartup01ListenerSetPreflight` → `V3Server03HttpRequestRaw` | anchored | pending_endpoint<br/><small>routecodex-v3-server/src/endpoint_handlers.rs</small> | build_v3_server_03_http_request_raw<br/><small>routecodex-v3-server/src/lib.rs</small> | `v3.foundation_p0_p2` |
| `v3-srv-http-error-01` | `V3Server03HttpRequestRaw` → `V3Error01SourceRaised` | anchored | project_http_input_error<br/><small>routecodex-v3-server/src/frame_builders.rs</small> | project_v3_http_boundary_error_via_sdk<br/><small>routecodex-v3-runtime/src/foundation.rs</small> | `v3.config_server_full_function` |
| `v3-srv-03` | `V3Server03HttpRequestRaw` → `V3Debug01NodeEventRegistered` | anchored | pending_endpoint<br/><small>routecodex-v3-server/src/endpoint_handlers.rs</small> | register_v3_debug_01_pending_endpoint_event<br/><small>routecodex-v3-debug/src/lib.rs</small> | `v3.foundation_p0_p2` |
| `v3-srv-04` | `V3Debug01NodeEventRegistered` → `V3Error06ClientProjected` | anchored | pending_endpoint<br/><small>routecodex-v3-server/src/endpoint_handlers.rs</small> | project_v3_pending_endpoint_error<br/><small>routecodex-v3-error/src/lib.rs</small> | `v3.foundation_p0_p2` |
| `v3-srv-05` | `V3Error06ClientProjected` → `V3ModelClientNoResponse` | anchored | responses_direct_output_response_with_console_for_protocol<br/><small>routecodex-v3-server/src/frame_builders.rs</small> | model_no_response_output<br/><small>routecodex-v3-server/src/frame_builders.rs</small> | `v3.foundation_p0_p2` |
| `v3-srv-06` | `V3ModelClientNoResponse` → `V3FrontTransportCloseoutState` | anchored | commit_model_transport_outcome<br/><small>routecodex-v3-server/src/frame_builders.rs</small> | model_transport_break_response<br/><small>routecodex-v3-server/src/frame_builders.rs</small> | `v3.foundation_p0_p2` |
| `v3-srv-07` | `V3ServerHttpFramingPolicy` → `HyperHttp1ParserPolicy` | anchored | serve_v3_front_http_connection<br/><small>routecodex-v3-server/src/restart_handoff.rs</small> | automatic_error_responses<br/><small>v3/vendor/hyper/src/server/conn/http1.rs</small> | `v3.runtime_restart_handoff_skeleton` |
| `v3-srv-08` | `HyperHttp1ParserPolicy` → `HyperConnectionParserPolicy` | anchored | serve_connection<br/><small>v3/vendor/hyper/src/server/conn/http1.rs</small> | set_automatic_error_responses<br/><small>v3/vendor/hyper/src/proto/h1/conn.rs</small> | `v3.runtime_restart_handoff_skeleton` |

## v3.debug_error_foundation.mainline

P3/P4 Runtime foundation: Server enters Runtime, Debug records side-channel evidence, Error traverses six adjacent nodes, Error owns the failure session scope, Provider owns health state.

Owner feature: `v3.debug_error_foundation`

```mermaid
flowchart TD
  subgraph c_40_v3_debug_error_foundation_mainline_m_v3_debug["v3-debug"]
    c_40_v3_debug_error_foundation_mainline_1["v3-debug<br/>V3DebugRuntime::start_trace<br/><small>routecodex-v3-debug/src/lib.rs</small>"]
    c_40_v3_debug_error_foundation_mainline_2["v3-debug<br/>V3DebugRuntime::capture_raw_request<br/><small>routecodex-v3-debug/src/lib.rs</small>"]
    c_40_v3_debug_error_foundation_mainline_3["v3-debug<br/>V3DebugRuntime::record_node_event<br/><small>routecodex-v3-debug/src/lib.rs</small>"]
    c_40_v3_debug_error_foundation_mainline_17["v3-debug<br/>V3DebugRuntime::build_dry_run_execution_plan<br/><small>routecodex-v3-debug/src/lib.rs</small>"]
    c_40_v3_debug_error_foundation_mainline_18["v3-debug<br/>V3DebugRuntime::start_snapshot_session<br/><small>routecodex-v3-debug/src/lib.rs</small>"]
  end
  subgraph c_40_v3_debug_error_foundation_mainline_m_v3_error["v3-error"]
    c_40_v3_debug_error_foundation_mainline_26["v3-error<br/>build_v3_error_01_source_raised_external<br/><small>routecodex-v3-error/src/lib.rs</small>"]
    c_40_v3_debug_error_foundation_mainline_27["v3-error<br/>build_v3_error_01_source_raised_internal<br/><small>routecodex-v3-error/src/lib.rs</small>"]
    c_40_v3_debug_error_foundation_mainline_29["v3-error<br/>V3ProviderFailureSessionScope::new<br/><small>routecodex-v3-error/src/lib.rs</small>"]
  end
  subgraph c_40_v3_debug_error_foundation_mainline_m_v3_provider_responses["v3-provider-responses"]
    c_40_v3_debug_error_foundation_mainline_20["v3-provider-responses<br/>V3ProviderHealthStore::record_provider_failure_in_session<br/><small>routecodex-v3-provider-responses/src/health.rs</small>"]
    c_40_v3_debug_error_foundation_mainline_21["v3-provider-responses<br/>V3ProviderSessionAvailabilityReader::availability<br/><small>routecodex-v3-provider-responses/src/health.rs</small>"]
    c_40_v3_debug_error_foundation_mainline_22["v3-provider-responses<br/>V3ProviderHealthStore::availability_for_session<br/><small>routecodex-v3-provider-responses/src/health.rs</small>"]
    c_40_v3_debug_error_foundation_mainline_24["v3-provider-responses<br/>V3ProviderHealthStore::record_provider_success_in_session<br/><small>routecodex-v3-provider-responses/src/health.rs</small>"]
    c_40_v3_debug_error_foundation_mainline_31["v3-provider-responses<br/>V3ProviderResp14Raw::from_sse<br/><small>routecodex-v3-provider-responses/src/raw_response.rs</small>"]
  end
  subgraph c_40_v3_debug_error_foundation_mainline_m_v3_runtime["v3-runtime"]
    c_40_v3_debug_error_foundation_mainline_0["v3-runtime<br/>execute_v3_foundation_pending_runtime<br/><small>routecodex-v3-runtime/src/foundation.rs</small>"]
    c_40_v3_debug_error_foundation_mainline_4["v3-runtime<br/>execute_v3_responses_direct_runtime_kernel_with_refill<br/><small>routecodex-v3-runtime/src/kernel/direct_kernel_entrypoints.rs</small>"]
    c_40_v3_debug_error_foundation_mainline_5["v3-runtime<br/>prepend_refill_observations<br/><small>routecodex-v3-runtime/src/kernel/direct_kernel_entrypoints.rs</small>"]
    c_40_v3_debug_error_foundation_mainline_7["v3-runtime<br/>project_v3_server_boundary_error_via_sdk<br/><small>routecodex-v3-runtime/src/foundation.rs</small>"]
    c_40_v3_debug_error_foundation_mainline_8["v3-runtime<br/>raise_v3_source_via_err01<br/><small>routecodex-v3-runtime/src/provider_failure_runtime_policy.rs</small>"]
    c_40_v3_debug_error_foundation_mainline_9["v3-runtime<br/>run_v3_error_02_to_05_decision_operators<br/><small>routecodex-v3-runtime/src/operation_runner/error_decision.rs</small>"]
    c_40_v3_debug_error_foundation_mainline_10["v3-runtime<br/>run_v3_err02_classified_operator<br/><small>routecodex-v3-runtime/src/operation_runner/operators/err02_classified.rs</small>"]
    c_40_v3_debug_error_foundation_mainline_11["v3-runtime<br/>run_v3_error_03_target_local_action_operator<br/><small>routecodex-v3-runtime/src/operation_runner/operators/err03_target_local_action.rs</small>"]
    c_40_v3_debug_error_foundation_mainline_12["v3-runtime<br/>run_v3_error_04_target_exhaustion_operator<br/><small>routecodex-v3-runtime/src/operation_runner/operators/err04_target_exhaustion.rs</small>"]
    c_40_v3_debug_error_foundation_mainline_13["v3-runtime<br/>execute_v3_operation_runner_error_err05_execution_decision<br/><small>routecodex-v3-runtime/src/operation_runner/operators/err05_execution_decision.rs</small>"]
    c_40_v3_debug_error_foundation_mainline_14["v3-runtime<br/>run_v3_error_06_terminal_projection_operator<br/><small>routecodex-v3-runtime/src/operation_runner/error_decision.rs</small>"]
    c_40_v3_debug_error_foundation_mainline_15["v3-runtime<br/>execute_v3_operation_runner_error_err06_client_projected<br/><small>routecodex-v3-runtime/src/operation_runner/operators/err06_client_projected.rs</small>"]
    c_40_v3_debug_error_foundation_mainline_16["v3-runtime<br/>execute_v3_responses_direct_dry_run_runtime<br/><small>routecodex-v3-runtime/src/kernel/direct_protocol_plan.rs</small>"]
    c_40_v3_debug_error_foundation_mainline_19["v3-runtime<br/>V3ProviderFailureRuntimeHealth::record_provider_failure_record<br/><small>routecodex-v3-runtime/src/provider_failure_runtime_policy.rs</small>"]
    c_40_v3_debug_error_foundation_mainline_23["v3-runtime<br/>V3ProviderFailureRuntimeHealth::record_provider_success_in_failure_scope<br/><small>routecodex-v3-runtime/src/provider_failure_runtime_policy.rs</small>"]
    c_40_v3_debug_error_foundation_mainline_25["v3-runtime<br/>build_v3_provider_error_source<br/><small>routecodex-v3-runtime/src/hooks.rs</small>"]
    c_40_v3_debug_error_foundation_mainline_30["v3-runtime<br/>V3DryRunNoNetworkTransport::send<br/><small>routecodex-v3-runtime/src/kernel/direct_protocol_plan.rs</small>"]
    c_40_v3_debug_error_foundation_mainline_32["v3-runtime<br/>collect_v3_response_dry_run_client_payload<br/><small>routecodex-v3-runtime/src/kernel/direct_protocol_plan.rs</small>"]
    c_40_v3_debug_error_foundation_mainline_37["v3-runtime<br/>build_v3_relay_provider_attempt_source<br/><small>routecodex-v3-runtime/src/provider_failure_runtime_policy.rs</small>"]
  end
  subgraph c_40_v3_debug_error_foundation_mainline_m_v3_runtime__hub_v1["v3-runtime::hub_v1"]
    c_40_v3_debug_error_foundation_mainline_33["v3-runtime::hub_v1<br/>V3ProviderRequestDryRunNoNetworkTransport::send<br/><small>routecodex-v3-runtime/src/hub_v1/operators/provider_compat/provider_request_dry_run.rs</small>"]
    c_40_v3_debug_error_foundation_mainline_34["v3-runtime::hub_v1<br/>captured_provider_response_for_dry_run<br/><small>routecodex-v3-runtime/src/hub_v1/operators/provider_compat/provider_request_dry_run.rs</small>"]
    c_40_v3_debug_error_foundation_mainline_35["v3-runtime::hub_v1<br/>execute_v3_anthropic_relay_response_dry_run_runtime<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/anthropic/anthropic_relay_runtime.rs</small>"]
    c_40_v3_debug_error_foundation_mainline_36["v3-runtime::hub_v1<br/>V3AnthropicRelayRuntimeOutput::client_response<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/anthropic/anthropic_relay_runtime_helpers.rs</small>"]
    c_40_v3_debug_error_foundation_mainline_38["v3-runtime::hub_v1<br/>handle_provider_failure_with_response_code_and_active_keys<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_runtime_shared.rs</small>"]
    c_40_v3_debug_error_foundation_mainline_39["v3-runtime::hub_v1<br/>build_v3_runtime_provider_failure_observation_from_policy_event<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_runtime_shared.rs</small>"]
  end
  subgraph c_40_v3_debug_error_foundation_mainline_m_v3_server["v3-server"]
    c_40_v3_debug_error_foundation_mainline_6["v3-server<br/>publish_v3_responses_closeout_observations<br/><small>routecodex-v3-server/src/live_snapshot_projections.rs</small>"]
    c_40_v3_debug_error_foundation_mainline_28["v3-server<br/>build_v3_provider_failure_session_scope_for_request<br/><small>routecodex-v3-server/src/lib.rs</small>"]
  end
  c_40_v3_debug_error_foundation_mainline_0 -->|v3-de-01<br/>V3Server03HttpRequestRaw → V3DebugTraceContextStarted| c_40_v3_debug_error_foundation_mainline_1
  c_40_v3_debug_error_foundation_mainline_0 -->|v3-de-02<br/>V3DebugTraceContextStarted → V3DebugRawCaptureStored| c_40_v3_debug_error_foundation_mainline_2
  c_40_v3_debug_error_foundation_mainline_0 -->|v3-de-03<br/>V3DebugTraceContextStarted → V3DebugEventLedgerRecorded| c_40_v3_debug_error_foundation_mainline_3
  c_40_v3_debug_error_foundation_mainline_4 -->|v3-responses-refill-observation-compose-01<br/>V3ResponsesDirectRuntimeOutput → V3RuntimeProviderFailureObservation| c_40_v3_debug_error_foundation_mainline_5
  c_40_v3_debug_error_foundation_mainline_6 -->|v3-responses-observation-closeout-01<br/>V3RuntimeProviderFailureObservation → V3DebugEventLedgerRecorded| c_40_v3_debug_error_foundation_mainline_3
  c_40_v3_debug_error_foundation_mainline_7 -->|v3-de-04<br/>V3Server03HttpRequestRaw → V3Error01SourceRaised| c_40_v3_debug_error_foundation_mainline_8
  c_40_v3_debug_error_foundation_mainline_9 -->|v3-de-05<br/>V3Error01SourceRaised → V3Error02Classified| c_40_v3_debug_error_foundation_mainline_10
  c_40_v3_debug_error_foundation_mainline_9 -->|v3-de-06<br/>V3Error02Classified → V3Error03TargetLocalAction| c_40_v3_debug_error_foundation_mainline_11
  c_40_v3_debug_error_foundation_mainline_9 -->|v3-de-07<br/>V3Error03TargetLocalAction → V3Error04TargetExhaustionDecision| c_40_v3_debug_error_foundation_mainline_12
  c_40_v3_debug_error_foundation_mainline_9 -->|v3-de-08<br/>V3Error04TargetExhaustionDecision → V3Error05ExecutionDecision| c_40_v3_debug_error_foundation_mainline_13
  c_40_v3_debug_error_foundation_mainline_14 -->|v3-de-09<br/>V3Error05ExecutionDecision → V3Error06ClientProjected| c_40_v3_debug_error_foundation_mainline_15
  c_40_v3_debug_error_foundation_mainline_16 -->|v3-de-10<br/>V3DryRunFixture → V3DryRunNoNetworkTerminalEffect| c_40_v3_debug_error_foundation_mainline_17
  c_40_v3_debug_error_foundation_mainline_16 -->|v3-de-11<br/>V3DebugTraceContextStarted → V3DebugSnapshotSessionRegistered| c_40_v3_debug_error_foundation_mainline_18
  c_40_v3_debug_error_foundation_mainline_19 -->|v3-de-12<br/>V3Error03TargetLocalAction → V3ProviderHealthStateMutated| c_40_v3_debug_error_foundation_mainline_20
  c_40_v3_debug_error_foundation_mainline_21 -->|v3-de-13<br/>V3ProviderHealthStateMutated → V3ProviderAvailabilityProjected| c_40_v3_debug_error_foundation_mainline_22
  c_40_v3_debug_error_foundation_mainline_19 -->|v3-de-14<br/>V3Transport13ResponsesHttpRequest → V3ProviderHealthStateMutated| c_40_v3_debug_error_foundation_mainline_20
  c_40_v3_debug_error_foundation_mainline_23 -->|v3-de-15<br/>V3ProviderResp14Raw → V3ProviderHealthStateMutated| c_40_v3_debug_error_foundation_mainline_24
  c_40_v3_debug_error_foundation_mainline_25 -->|v3-de-16<br/>V3ProviderError → V3Error01SourceRaised| c_40_v3_debug_error_foundation_mainline_26
  c_40_v3_debug_error_foundation_mainline_25 -->|v3-de-17<br/>V3ProviderError → V3Error01SourceRaised| c_40_v3_debug_error_foundation_mainline_27
  c_40_v3_debug_error_foundation_mainline_28 -->|v3-de-18<br/>V3Server03HttpRequestRaw → V3ProviderFailureSessionScope| c_40_v3_debug_error_foundation_mainline_29
  c_40_v3_debug_error_foundation_mainline_30 -->|v3-de-19<br/>V3DryRunFixture → V3ProviderResp14Raw| c_40_v3_debug_error_foundation_mainline_31
  c_40_v3_debug_error_foundation_mainline_16 -->|v3-de-20<br/>V3Resp15ClientPayload → V3DryRunResponseReplayCaptured| c_40_v3_debug_error_foundation_mainline_32
  c_40_v3_debug_error_foundation_mainline_33 -->|v3-de-21<br/>V3DryRunFixture → V3ProviderResp14Raw| c_40_v3_debug_error_foundation_mainline_34
  c_40_v3_debug_error_foundation_mainline_35 -->|v3-de-22<br/>V3AnthropicRelayRuntimeOutput → V3DryRunResponseReplayCaptured| c_40_v3_debug_error_foundation_mainline_36
  c_40_v3_debug_error_foundation_mainline_37 -->|v3-de-23<br/>V3ProviderAttemptFailed → V3Error01SourceRaised| c_40_v3_debug_error_foundation_mainline_26
  c_40_v3_debug_error_foundation_mainline_38 -->|v3-de-24<br/>V3Error01SourceRaised → V3RuntimeProviderFailureObservation| c_40_v3_debug_error_foundation_mainline_39
```

| Step | Node edge | Status | Caller | Callee | Owner |
| --- | --- | --- | --- | --- | --- |
| `v3-de-01` | `V3Server03HttpRequestRaw` → `V3DebugTraceContextStarted` | anchored | execute_v3_foundation_pending_runtime<br/><small>routecodex-v3-runtime/src/foundation.rs</small> | V3DebugRuntime::start_trace<br/><small>routecodex-v3-debug/src/lib.rs</small> | `v3.debug_error_foundation` |
| `v3-de-02` | `V3DebugTraceContextStarted` → `V3DebugRawCaptureStored` | anchored | execute_v3_foundation_pending_runtime<br/><small>routecodex-v3-runtime/src/foundation.rs</small> | V3DebugRuntime::capture_raw_request<br/><small>routecodex-v3-debug/src/lib.rs</small> | `v3.debug_error_foundation` |
| `v3-de-03` | `V3DebugTraceContextStarted` → `V3DebugEventLedgerRecorded` | anchored | execute_v3_foundation_pending_runtime<br/><small>routecodex-v3-runtime/src/foundation.rs</small> | V3DebugRuntime::record_node_event<br/><small>routecodex-v3-debug/src/lib.rs</small> | `v3.debug_error_foundation` |
| `v3-responses-refill-observation-compose-01` | `V3ResponsesDirectRuntimeOutput` → `V3RuntimeProviderFailureObservation` | anchored | execute_v3_responses_direct_runtime_kernel_with_refill<br/><small>routecodex-v3-runtime/src/kernel/direct_kernel_entrypoints.rs</small> | prepend_refill_observations<br/><small>routecodex-v3-runtime/src/kernel/direct_kernel_entrypoints.rs</small> | `v3.debug_error_foundation` |
| `v3-responses-observation-closeout-01` | `V3RuntimeProviderFailureObservation` → `V3DebugEventLedgerRecorded` | anchored | publish_v3_responses_closeout_observations<br/><small>routecodex-v3-server/src/live_snapshot_projections.rs</small> | V3DebugRuntime::record_node_event<br/><small>routecodex-v3-debug/src/lib.rs</small> | `v3.debug_error_foundation` |
| `v3-de-04` | `V3Server03HttpRequestRaw` → `V3Error01SourceRaised` | anchored | project_v3_server_boundary_error_via_sdk<br/><small>routecodex-v3-runtime/src/foundation.rs</small> | raise_v3_source_via_err01<br/><small>routecodex-v3-runtime/src/provider_failure_runtime_policy.rs</small> | `v3.debug_error_foundation` |
| `v3-de-05` | `V3Error01SourceRaised` → `V3Error02Classified` | anchored | run_v3_error_02_to_05_decision_operators<br/><small>routecodex-v3-runtime/src/operation_runner/error_decision.rs</small> | run_v3_err02_classified_operator<br/><small>routecodex-v3-runtime/src/operation_runner/operators/err02_classified.rs</small> | `v3.debug_error_foundation` |
| `v3-de-06` | `V3Error02Classified` → `V3Error03TargetLocalAction` | anchored | run_v3_error_02_to_05_decision_operators<br/><small>routecodex-v3-runtime/src/operation_runner/error_decision.rs</small> | run_v3_error_03_target_local_action_operator<br/><small>routecodex-v3-runtime/src/operation_runner/operators/err03_target_local_action.rs</small> | `v3.debug_error_foundation` |
| `v3-de-07` | `V3Error03TargetLocalAction` → `V3Error04TargetExhaustionDecision` | anchored | run_v3_error_02_to_05_decision_operators<br/><small>routecodex-v3-runtime/src/operation_runner/error_decision.rs</small> | run_v3_error_04_target_exhaustion_operator<br/><small>routecodex-v3-runtime/src/operation_runner/operators/err04_target_exhaustion.rs</small> | `v3.debug_error_foundation` |
| `v3-de-08` | `V3Error04TargetExhaustionDecision` → `V3Error05ExecutionDecision` | anchored | run_v3_error_02_to_05_decision_operators<br/><small>routecodex-v3-runtime/src/operation_runner/error_decision.rs</small> | execute_v3_operation_runner_error_err05_execution_decision<br/><small>routecodex-v3-runtime/src/operation_runner/operators/err05_execution_decision.rs</small> | `v3.debug_error_foundation` |
| `v3-de-09` | `V3Error05ExecutionDecision` → `V3Error06ClientProjected` | anchored | run_v3_error_06_terminal_projection_operator<br/><small>routecodex-v3-runtime/src/operation_runner/error_decision.rs</small> | execute_v3_operation_runner_error_err06_client_projected<br/><small>routecodex-v3-runtime/src/operation_runner/operators/err06_client_projected.rs</small> | `v3.debug_error_foundation` |
| `v3-de-10` | `V3DryRunFixture` → `V3DryRunNoNetworkTerminalEffect` | anchored | execute_v3_responses_direct_dry_run_runtime<br/><small>routecodex-v3-runtime/src/kernel/direct_protocol_plan.rs</small> | V3DebugRuntime::build_dry_run_execution_plan<br/><small>routecodex-v3-debug/src/lib.rs</small> | `v3.debug_error_foundation` |
| `v3-de-11` | `V3DebugTraceContextStarted` → `V3DebugSnapshotSessionRegistered` | anchored | execute_v3_responses_direct_dry_run_runtime<br/><small>routecodex-v3-runtime/src/kernel/direct_protocol_plan.rs</small> | V3DebugRuntime::start_snapshot_session<br/><small>routecodex-v3-debug/src/lib.rs</small> | `v3.debug_error_foundation` |
| `v3-de-12` | `V3Error03TargetLocalAction` → `V3ProviderHealthStateMutated` | anchored | V3ProviderFailureRuntimeHealth::record_provider_failure_record<br/><small>routecodex-v3-runtime/src/provider_failure_runtime_policy.rs</small> | V3ProviderHealthStore::record_provider_failure_in_session<br/><small>routecodex-v3-provider-responses/src/health.rs</small> | `v3.debug_error_foundation` |
| `v3-de-13` | `V3ProviderHealthStateMutated` → `V3ProviderAvailabilityProjected` | anchored | V3ProviderSessionAvailabilityReader::availability<br/><small>routecodex-v3-provider-responses/src/health.rs</small> | V3ProviderHealthStore::availability_for_session<br/><small>routecodex-v3-provider-responses/src/health.rs</small> | `v3.debug_error_foundation` |
| `v3-de-14` | `V3Transport13ResponsesHttpRequest` → `V3ProviderHealthStateMutated` | anchored | V3ProviderFailureRuntimeHealth::record_provider_failure_record<br/><small>routecodex-v3-runtime/src/provider_failure_runtime_policy.rs</small> | V3ProviderHealthStore::record_provider_failure_in_session<br/><small>routecodex-v3-provider-responses/src/health.rs</small> | `v3.debug_error_foundation` |
| `v3-de-15` | `V3ProviderResp14Raw` → `V3ProviderHealthStateMutated` | anchored | V3ProviderFailureRuntimeHealth::record_provider_success_in_failure_scope<br/><small>routecodex-v3-runtime/src/provider_failure_runtime_policy.rs</small> | V3ProviderHealthStore::record_provider_success_in_session<br/><small>routecodex-v3-provider-responses/src/health.rs</small> | `v3.debug_error_foundation` |
| `v3-de-16` | `V3ProviderError` → `V3Error01SourceRaised` | anchored | build_v3_provider_error_source<br/><small>routecodex-v3-runtime/src/hooks.rs</small> | build_v3_error_01_source_raised_external<br/><small>routecodex-v3-error/src/lib.rs</small> | `v3.debug_error_foundation` |
| `v3-de-17` | `V3ProviderError` → `V3Error01SourceRaised` | anchored | build_v3_provider_error_source<br/><small>routecodex-v3-runtime/src/hooks.rs</small> | build_v3_error_01_source_raised_internal<br/><small>routecodex-v3-error/src/lib.rs</small> | `v3.debug_error_foundation` |
| `v3-de-18` | `V3Server03HttpRequestRaw` → `V3ProviderFailureSessionScope` | anchored | build_v3_provider_failure_session_scope_for_request<br/><small>routecodex-v3-server/src/lib.rs</small> | V3ProviderFailureSessionScope::new<br/><small>routecodex-v3-error/src/lib.rs</small> | `v3.debug_error_foundation` |
| `v3-de-19` | `V3DryRunFixture` → `V3ProviderResp14Raw` | anchored | V3DryRunNoNetworkTransport::send<br/><small>routecodex-v3-runtime/src/kernel/direct_protocol_plan.rs</small> | V3ProviderResp14Raw::from_sse<br/><small>routecodex-v3-provider-responses/src/raw_response.rs</small> | `v3.debug_error_foundation` |
| `v3-de-20` | `V3Resp15ClientPayload` → `V3DryRunResponseReplayCaptured` | anchored | execute_v3_responses_direct_dry_run_runtime<br/><small>routecodex-v3-runtime/src/kernel/direct_protocol_plan.rs</small> | collect_v3_response_dry_run_client_payload<br/><small>routecodex-v3-runtime/src/kernel/direct_protocol_plan.rs</small> | `v3.debug_error_foundation` |
| `v3-de-21` | `V3DryRunFixture` → `V3ProviderResp14Raw` | anchored | V3ProviderRequestDryRunNoNetworkTransport::send<br/><small>routecodex-v3-runtime/src/hub_v1/operators/provider_compat/provider_request_dry_run.rs</small> | captured_provider_response_for_dry_run<br/><small>routecodex-v3-runtime/src/hub_v1/operators/provider_compat/provider_request_dry_run.rs</small> | `v3.debug_error_foundation` |
| `v3-de-22` | `V3AnthropicRelayRuntimeOutput` → `V3DryRunResponseReplayCaptured` | anchored | execute_v3_anthropic_relay_response_dry_run_runtime<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/anthropic/anthropic_relay_runtime.rs</small> | V3AnthropicRelayRuntimeOutput::client_response<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/anthropic/anthropic_relay_runtime_helpers.rs</small> | `v3.debug_error_foundation` |
| `v3-de-23` | `V3ProviderAttemptFailed` → `V3Error01SourceRaised` | anchored | build_v3_relay_provider_attempt_source<br/><small>routecodex-v3-runtime/src/provider_failure_runtime_policy.rs</small> | build_v3_error_01_source_raised_external<br/><small>routecodex-v3-error/src/lib.rs</small> | `v3.debug_error_foundation` |
| `v3-de-24` | `V3Error01SourceRaised` → `V3RuntimeProviderFailureObservation` | anchored | handle_provider_failure_with_response_code_and_active_keys<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_runtime_shared.rs</small> | build_v3_runtime_provider_failure_observation_from_policy_event<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_runtime_shared.rs</small> | `v3.debug_error_foundation` |

## v3.anthropic_relay.controlled_runtime

Controlled Anthropic /v1/messages Relay request through the sole Hub v1 lifecycle, generic Responses transport, Error01-06, and the sole Anthropic client projection exit.

Owner feature: `v3.anthropic_relay_runtime_integration`

```mermaid
flowchart TD
  subgraph c_41_v3_anthropic_relay_controlled_runtime_m_v3_provider_responses["v3-provider-responses"]
    c_41_v3_anthropic_relay_controlled_runtime_13["v3-provider-responses<br/>ResponsesTransport::send<br/><small>routecodex-v3-provider-responses/src/transport.rs</small>"]
  end
  subgraph c_41_v3_anthropic_relay_controlled_runtime_m_v3_runtime__hub_v1["v3-runtime::hub_v1"]
    c_41_v3_anthropic_relay_controlled_runtime_1["v3-runtime::hub_v1<br/>execute_v3_anthropic_relay_runtime_with_default_transport<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/anthropic/anthropic_relay_runtime.rs</small>"]
    c_41_v3_anthropic_relay_controlled_runtime_2["v3-runtime::hub_v1<br/>execute_v3_anthropic_relay_runtime<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/anthropic/anthropic_relay_runtime.rs</small>"]
    c_41_v3_anthropic_relay_controlled_runtime_3["v3-runtime::hub_v1<br/>run_v3_anthropic_relay_runtime_req_inbound<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/anthropic/anthropic_relay_hooks.rs</small>"]
    c_41_v3_anthropic_relay_controlled_runtime_4["v3-runtime::hub_v1<br/>V3HubRelayRequestHooks::run_from_normalized_with_events<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_request.rs</small>"]
    c_41_v3_anthropic_relay_controlled_runtime_5["v3-runtime::hub_v1<br/>build_v3_hub_req_chat_process_04_from_v3_hub_req_inbound_02<br/><small>routecodex-v3-runtime/src/hub_v1/req_chat_process_04_governed.rs</small>"]
    c_41_v3_anthropic_relay_controlled_runtime_6["v3-runtime::hub_v1<br/>build_v3_hub_req_execution_05_from_v3_hub_req_chat_process_04<br/><small>routecodex-v3-runtime/src/hub_v1/req_execution_05_planned.rs</small>"]
    c_41_v3_anthropic_relay_controlled_runtime_7["v3-runtime::hub_v1<br/>build_v3_hub_req_target_06_from_v3_hub_req_execution_05<br/><small>routecodex-v3-runtime/src/hub_v1/req_target_06_resolved.rs</small>"]
    c_41_v3_anthropic_relay_controlled_runtime_8["v3-runtime::hub_v1<br/>build_v3_hub_req_outbound_07_from_v3_hub_req_target_06<br/><small>routecodex-v3-runtime/src/hub_v1/req_outbound_07_provider_semantic.rs</small>"]
    c_41_v3_anthropic_relay_controlled_runtime_9["v3-runtime::hub_v1<br/>build_provider_req_compat_06_from_v3_hub_req_outbound_07<br/><small>routecodex-v3-runtime/src/hub_v1/provider_req_compat_06_provider_compat.rs</small>"]
    c_41_v3_anthropic_relay_controlled_runtime_10["v3-runtime::hub_v1<br/>build_v3_provider_req_outbound_08_wire_from_compat_06<br/><small>routecodex-v3-runtime/src/hub_v1/provider_req_outbound_08_wire_payload.rs</small>"]
    c_41_v3_anthropic_relay_controlled_runtime_11["v3-runtime::hub_v1<br/>run_v3_relay_request_outbound_graph<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_runtime_core.rs</small>"]
    c_41_v3_anthropic_relay_controlled_runtime_12["v3-runtime::hub_v1<br/>construct_provider_transport_request<br/><small>routecodex-v3-runtime/src/hub_v1/provider_compat_shared.rs</small>"]
    c_41_v3_anthropic_relay_controlled_runtime_14["v3-runtime::hub_v1<br/>build_provider_resp_compat_02_from_v3_provider_resp_inbound_01<br/><small>routecodex-v3-runtime/src/hub_v1/provider_resp_compat_02_provider_compat.rs</small>"]
    c_41_v3_anthropic_relay_controlled_runtime_15["v3-runtime::hub_v1<br/>build_v3_hub_resp_inbound_02_from_provider_resp_compat_02<br/><small>routecodex-v3-runtime/src/hub_v1/resp_inbound_02_normalized.rs</small>"]
    c_41_v3_anthropic_relay_controlled_runtime_16["v3-runtime::hub_v1<br/>V3HubRelayResponseHookRegistry::govern<br/><small>routecodex-v3-runtime/src/hub_v1/resp_chat_process_03_governed.rs</small>"]
    c_41_v3_anthropic_relay_controlled_runtime_17["v3-runtime::hub_v1<br/>run_v3_relay_response_json_graph<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_runtime_core.rs</small>"]
    c_41_v3_anthropic_relay_controlled_runtime_18["v3-runtime::hub_v1<br/>InverseProjectClientResponseOperator::new<br/><small>routecodex-v3-runtime/src/hub_v1/resp_outbound_05_client_semantic.rs</small>"]
    c_41_v3_anthropic_relay_controlled_runtime_19["v3-runtime::hub_v1<br/>project_buffered_sse_response<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/anthropic/anthropic_relay_runtime.rs</small>"]
    c_41_v3_anthropic_relay_controlled_runtime_20["v3-runtime::hub_v1<br/>project_v3_anthropic_client_response_for_provider<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/anthropic/anthropic_relay_runtime_codec.rs</small>"]
    c_41_v3_anthropic_relay_controlled_runtime_21["v3-runtime::hub_v1<br/>FrameCommittedClientResponseJsonOperator::new<br/><small>routecodex-v3-runtime/src/hub_v1/server_resp_outbound_06_client_frame.rs</small>"]
  end
  subgraph c_41_v3_anthropic_relay_controlled_runtime_m_v3_server["v3-server"]
    c_41_v3_anthropic_relay_controlled_runtime_0["v3-server<br/>execute_v3_anthropic_messages_request<br/><small>routecodex-v3-server/src/executors.rs</small>"]
  end
  c_41_v3_anthropic_relay_controlled_runtime_0 -->|v3-anthropic-relay-01<br/>V3ServerValidatedMessagesRequest → V3HubReqInbound01ClientRaw| c_41_v3_anthropic_relay_controlled_runtime_1
  c_41_v3_anthropic_relay_controlled_runtime_2 -->|v3-anthropic-relay-02<br/>V3HubReqInbound01ClientRaw → V3HubReqInbound02Normalized| c_41_v3_anthropic_relay_controlled_runtime_3
  c_41_v3_anthropic_relay_controlled_runtime_4 -->|v3-anthropic-relay-03<br/>V3HubReqInbound02Normalized → V3HubReqChatProcess04Governed| c_41_v3_anthropic_relay_controlled_runtime_5
  c_41_v3_anthropic_relay_controlled_runtime_2 -->|v3-anthropic-relay-05<br/>V3HubReqChatProcess04Governed → V3HubReqExecution05Planned| c_41_v3_anthropic_relay_controlled_runtime_6
  c_41_v3_anthropic_relay_controlled_runtime_2 -->|v3-anthropic-relay-06<br/>V3HubReqExecution05Planned → V3HubReqTarget06Resolved| c_41_v3_anthropic_relay_controlled_runtime_7
  c_41_v3_anthropic_relay_controlled_runtime_2 -->|v3-anthropic-relay-07<br/>V3HubReqTarget06Resolved → V3HubReqOutbound07ProviderSemantic| c_41_v3_anthropic_relay_controlled_runtime_8
  c_41_v3_anthropic_relay_controlled_runtime_2 -->|v3-anthropic-relay-08<br/>V3HubReqOutbound07ProviderSemantic → ProviderReqCompat06ProviderCompat| c_41_v3_anthropic_relay_controlled_runtime_9
  c_41_v3_anthropic_relay_controlled_runtime_2 -->|v3-anthropic-relay-09<br/>ProviderReqCompat06ProviderCompat → V3ProviderReqOutbound08WirePayload| c_41_v3_anthropic_relay_controlled_runtime_10
  c_41_v3_anthropic_relay_controlled_runtime_11 -->|v3-anthropic-relay-10<br/>V3ProviderReqOutbound08WirePayload → V3ProviderReqOutbound09TransportRequest| c_41_v3_anthropic_relay_controlled_runtime_12
  c_41_v3_anthropic_relay_controlled_runtime_2 -->|v3-anthropic-relay-11<br/>V3ProviderReqOutbound09TransportRequest → V3ProviderRespInbound01Raw| c_41_v3_anthropic_relay_controlled_runtime_13
  c_41_v3_anthropic_relay_controlled_runtime_2 -->|v3-anthropic-relay-12<br/>V3ProviderRespInbound01Raw → ProviderRespCompat02ProviderCompat| c_41_v3_anthropic_relay_controlled_runtime_14
  c_41_v3_anthropic_relay_controlled_runtime_2 -->|v3-anthropic-relay-13<br/>ProviderRespCompat02ProviderCompat → V3HubRespInbound02Normalized| c_41_v3_anthropic_relay_controlled_runtime_15
  c_41_v3_anthropic_relay_controlled_runtime_2 -->|v3-anthropic-relay-14<br/>V3HubRespInbound02Normalized → V3HubRespChatProcess03Governed| c_41_v3_anthropic_relay_controlled_runtime_16
  c_41_v3_anthropic_relay_controlled_runtime_17 -->|v3-anthropic-relay-15<br/>V3HubRespChatProcess03Governed → V3HubRespOutbound05ClientSemantic| c_41_v3_anthropic_relay_controlled_runtime_18
  c_41_v3_anthropic_relay_controlled_runtime_19 -->|v3-anthropic-relay-client-intent-projection-01<br/>V3HubRespChatProcess03Governed → V3HubRespOutbound05ClientSemantic| c_41_v3_anthropic_relay_controlled_runtime_20
  c_41_v3_anthropic_relay_controlled_runtime_17 -->|v3-anthropic-relay-16<br/>V3HubRespOutbound05ClientSemantic → V3ServerRespOutbound06ClientFrame| c_41_v3_anthropic_relay_controlled_runtime_21
```

| Step | Node edge | Status | Caller | Callee | Owner |
| --- | --- | --- | --- | --- | --- |
| `v3-anthropic-relay-01` | `V3ServerValidatedMessagesRequest` → `V3HubReqInbound01ClientRaw` | anchored | execute_v3_anthropic_messages_request<br/><small>routecodex-v3-server/src/executors.rs</small> | execute_v3_anthropic_relay_runtime_with_default_transport<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/anthropic/anthropic_relay_runtime.rs</small> | `v3.anthropic_relay_runtime_integration` |
| `v3-anthropic-relay-02` | `V3HubReqInbound01ClientRaw` → `V3HubReqInbound02Normalized` | anchored | execute_v3_anthropic_relay_runtime<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/anthropic/anthropic_relay_runtime.rs</small> | run_v3_anthropic_relay_runtime_req_inbound<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/anthropic/anthropic_relay_hooks.rs</small> | `v3.anthropic_relay_runtime_integration` |
| `v3-anthropic-relay-03` | `V3HubReqInbound02Normalized` → `V3HubReqChatProcess04Governed` | anchored | V3HubRelayRequestHooks::run_from_normalized_with_events<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_request.rs</small> | build_v3_hub_req_chat_process_04_from_v3_hub_req_inbound_02<br/><small>routecodex-v3-runtime/src/hub_v1/req_chat_process_04_governed.rs</small> | `v3.anthropic_relay_runtime_integration` |
| `v3-anthropic-relay-05` | `V3HubReqChatProcess04Governed` → `V3HubReqExecution05Planned` | anchored | execute_v3_anthropic_relay_runtime<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/anthropic/anthropic_relay_runtime.rs</small> | build_v3_hub_req_execution_05_from_v3_hub_req_chat_process_04<br/><small>routecodex-v3-runtime/src/hub_v1/req_execution_05_planned.rs</small> | `v3.anthropic_relay_runtime_integration` |
| `v3-anthropic-relay-06` | `V3HubReqExecution05Planned` → `V3HubReqTarget06Resolved` | anchored | execute_v3_anthropic_relay_runtime<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/anthropic/anthropic_relay_runtime.rs</small> | build_v3_hub_req_target_06_from_v3_hub_req_execution_05<br/><small>routecodex-v3-runtime/src/hub_v1/req_target_06_resolved.rs</small> | `v3.anthropic_relay_runtime_integration` |
| `v3-anthropic-relay-07` | `V3HubReqTarget06Resolved` → `V3HubReqOutbound07ProviderSemantic` | anchored | execute_v3_anthropic_relay_runtime<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/anthropic/anthropic_relay_runtime.rs</small> | build_v3_hub_req_outbound_07_from_v3_hub_req_target_06<br/><small>routecodex-v3-runtime/src/hub_v1/req_outbound_07_provider_semantic.rs</small> | `v3.anthropic_relay_runtime_integration` |
| `v3-anthropic-relay-08` | `V3HubReqOutbound07ProviderSemantic` → `ProviderReqCompat06ProviderCompat` | anchored | execute_v3_anthropic_relay_runtime<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/anthropic/anthropic_relay_runtime.rs</small> | build_provider_req_compat_06_from_v3_hub_req_outbound_07<br/><small>routecodex-v3-runtime/src/hub_v1/provider_req_compat_06_provider_compat.rs</small> | `v3.anthropic_relay_runtime_integration` |
| `v3-anthropic-relay-09` | `ProviderReqCompat06ProviderCompat` → `V3ProviderReqOutbound08WirePayload` | anchored | execute_v3_anthropic_relay_runtime<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/anthropic/anthropic_relay_runtime.rs</small> | build_v3_provider_req_outbound_08_wire_from_compat_06<br/><small>routecodex-v3-runtime/src/hub_v1/provider_req_outbound_08_wire_payload.rs</small> | `v3.anthropic_relay_runtime_integration` |
| `v3-anthropic-relay-10` | `V3ProviderReqOutbound08WirePayload` → `V3ProviderReqOutbound09TransportRequest` | anchored | run_v3_relay_request_outbound_graph<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_runtime_core.rs</small> | construct_provider_transport_request<br/><small>routecodex-v3-runtime/src/hub_v1/provider_compat_shared.rs</small> | `v3.anthropic_relay_runtime_integration` |
| `v3-anthropic-relay-11` | `V3ProviderReqOutbound09TransportRequest` → `V3ProviderRespInbound01Raw` | anchored | execute_v3_anthropic_relay_runtime<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/anthropic/anthropic_relay_runtime.rs</small> | ResponsesTransport::send<br/><small>routecodex-v3-provider-responses/src/transport.rs</small> | `v3.anthropic_relay_runtime_integration` |
| `v3-anthropic-relay-12` | `V3ProviderRespInbound01Raw` → `ProviderRespCompat02ProviderCompat` | anchored | execute_v3_anthropic_relay_runtime<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/anthropic/anthropic_relay_runtime.rs</small> | build_provider_resp_compat_02_from_v3_provider_resp_inbound_01<br/><small>routecodex-v3-runtime/src/hub_v1/provider_resp_compat_02_provider_compat.rs</small> | `v3.anthropic_relay_runtime_integration` |
| `v3-anthropic-relay-13` | `ProviderRespCompat02ProviderCompat` → `V3HubRespInbound02Normalized` | anchored | execute_v3_anthropic_relay_runtime<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/anthropic/anthropic_relay_runtime.rs</small> | build_v3_hub_resp_inbound_02_from_provider_resp_compat_02<br/><small>routecodex-v3-runtime/src/hub_v1/resp_inbound_02_normalized.rs</small> | `v3.anthropic_relay_runtime_integration` |
| `v3-anthropic-relay-14` | `V3HubRespInbound02Normalized` → `V3HubRespChatProcess03Governed` | anchored | execute_v3_anthropic_relay_runtime<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/anthropic/anthropic_relay_runtime.rs</small> | V3HubRelayResponseHookRegistry::govern<br/><small>routecodex-v3-runtime/src/hub_v1/resp_chat_process_03_governed.rs</small> | `v3.anthropic_relay_runtime_integration` |
| `v3-anthropic-relay-15` | `V3HubRespChatProcess03Governed` → `V3HubRespOutbound05ClientSemantic` | anchored | run_v3_relay_response_json_graph<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_runtime_core.rs</small> | InverseProjectClientResponseOperator::new<br/><small>routecodex-v3-runtime/src/hub_v1/resp_outbound_05_client_semantic.rs</small> | `v3.anthropic_relay_runtime_integration` |
| `v3-anthropic-relay-client-intent-projection-01` | `V3HubRespChatProcess03Governed` → `V3HubRespOutbound05ClientSemantic` | anchored | project_buffered_sse_response<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/anthropic/anthropic_relay_runtime.rs</small> | project_v3_anthropic_client_response_for_provider<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/anthropic/anthropic_relay_runtime_codec.rs</small> | `v3.anthropic_relay_runtime_integration` |
| `v3-anthropic-relay-16` | `V3HubRespOutbound05ClientSemantic` → `V3ServerRespOutbound06ClientFrame` | anchored | run_v3_relay_response_json_graph<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_runtime_core.rs</small> | FrameCommittedClientResponseJsonOperator::new<br/><small>routecodex-v3-runtime/src/hub_v1/server_resp_outbound_06_client_frame.rs</small> | `v3.anthropic_relay_runtime_integration` |

## v3.responses.websocket_v2.transport_hardening

Provider-owned Responses WebSocket mode request/session lifecycle; RouteCodex internal transport name is websocket_v2, handshake sends OpenAI-Beta responses_websockets=2026-02-06, same-stream WebSocket event aggregation is limited to producing V3ProviderResp14Raw, and only terminal drain permits exact-session reuse while early drop, error, disconnect, and protocol failure discard the connection.

Owner feature: `v3.responses_websocket_v2_transport_hardening`

```mermaid
flowchart TD
  subgraph c_42_v3_responses_websocket_v2_transport_hardening_m_v3_provider_responses["v3-provider-responses"]
    c_42_v3_responses_websocket_v2_transport_hardening_0["v3-provider-responses<br/>ResponsesTransport::send<br/><small>routecodex-v3-provider-responses/src/transport.rs</small>"]
    c_42_v3_responses_websocket_v2_transport_hardening_1["v3-provider-responses<br/>ProviderResponsesTransport::send_websocket_v2<br/><small>routecodex-v3-provider-responses/src/transport.rs</small>"]
    c_42_v3_responses_websocket_v2_transport_hardening_2["v3-provider-responses<br/>websocket_sse_stream<br/><small>routecodex-v3-provider-responses/src/transport/websocket.rs</small>"]
  end
  c_42_v3_responses_websocket_v2_transport_hardening_0 -->|v3-ws2-01<br/>V3Transport13ResponsesRequest → V3ProviderResponsesWebSocketSession| c_42_v3_responses_websocket_v2_transport_hardening_1
  c_42_v3_responses_websocket_v2_transport_hardening_1 -->|v3-ws2-02<br/>V3ProviderResponsesWebSocketSession → V3ProviderResp14Raw| c_42_v3_responses_websocket_v2_transport_hardening_2
```

| Step | Node edge | Status | Caller | Callee | Owner |
| --- | --- | --- | --- | --- | --- |
| `v3-ws2-01` | `V3Transport13ResponsesRequest` → `V3ProviderResponsesWebSocketSession` | anchored | ResponsesTransport::send<br/><small>routecodex-v3-provider-responses/src/transport.rs</small> | ProviderResponsesTransport::send_websocket_v2<br/><small>routecodex-v3-provider-responses/src/transport.rs</small> | `v3.responses_websocket_v2_transport_hardening` |
| `v3-ws2-02` | `V3ProviderResponsesWebSocketSession` → `V3ProviderResp14Raw` | anchored | ProviderResponsesTransport::send_websocket_v2<br/><small>routecodex-v3-provider-responses/src/transport.rs</small> | websocket_sse_stream<br/><small>routecodex-v3-provider-responses/src/transport/websocket.rs</small> | `v3.responses_websocket_v2_transport_hardening` |

## v3.openai_chat_relay.controlled_runtime

Controlled /v1/chat/completions Relay through the sole Hub v1 request/response lifecycle; SSE is incrementally projected by Runtime and transported by Server without materialization.

Owner feature: `v3.openai_chat_relay_runtime_integration`
Manifest: `docs/architecture/manifests/v3.openai_chat_relay.controlled_runtime.mainline.yml`

```mermaid
flowchart TD
  subgraph c_43_v3_openai_chat_relay_controlled_runtime_m_v3_provider_responses["v3-provider-responses"]
    c_43_v3_openai_chat_relay_controlled_runtime_13["v3-provider-responses<br/>ResponsesTransport::send<br/><small>routecodex-v3-provider-responses/src/transport.rs</small>"]
  end
  subgraph c_43_v3_openai_chat_relay_controlled_runtime_m_v3_runtime["v3-runtime"]
    c_43_v3_openai_chat_relay_controlled_runtime_26["v3-runtime<br/>run_v3_plan_execution_operator_with_probes<br/><small>routecodex-v3-runtime/src/operation_runner/plan_execution.rs</small>"]
    c_43_v3_openai_chat_relay_controlled_runtime_27["v3-runtime<br/>execute_plan<br/><small>routecodex-v3-runtime/src/operation_runner/plan_execution.rs</small>"]
    c_43_v3_openai_chat_relay_controlled_runtime_28["v3-runtime<br/>step_v3_target_planning_with_admission_sync<br/><small>routecodex-v3-runtime/src/provider_failure_runtime_policy/cooldown_rescue.rs</small>"]
  end
  subgraph c_43_v3_openai_chat_relay_controlled_runtime_m_v3_runtime__hub_v1["v3-runtime::hub_v1"]
    c_43_v3_openai_chat_relay_controlled_runtime_1["v3-runtime::hub_v1<br/>execute_v3_openai_chat_relay_runtime_with_active_keys<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/openai_chat/openai_chat_relay_runtime.rs</small>"]
    c_43_v3_openai_chat_relay_controlled_runtime_2["v3-runtime::hub_v1<br/>execute_v3_openai_chat_relay_runtime<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/openai_chat/openai_chat_relay_runtime.rs</small>"]
    c_43_v3_openai_chat_relay_controlled_runtime_3["v3-runtime::hub_v1<br/>build_v3_hub_req_inbound_02_result_from_v3_hub_req_inbound_01<br/><small>routecodex-v3-runtime/src/hub_v1/req_inbound_02_normalized.rs</small>"]
    c_43_v3_openai_chat_relay_controlled_runtime_4["v3-runtime::hub_v1<br/>V3HubRelayRequestHooks::run_from_normalized<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_request.rs</small>"]
    c_43_v3_openai_chat_relay_controlled_runtime_5["v3-runtime::hub_v1<br/>build_v3_hub_req_chat_process_04_from_v3_hub_req_inbound_02<br/><small>routecodex-v3-runtime/src/hub_v1/req_chat_process_04_governed.rs</small>"]
    c_43_v3_openai_chat_relay_controlled_runtime_6["v3-runtime::hub_v1<br/>build_v3_hub_req_execution_05_from_v3_hub_req_chat_process_04<br/><small>routecodex-v3-runtime/src/hub_v1/req_execution_05_planned.rs</small>"]
    c_43_v3_openai_chat_relay_controlled_runtime_7["v3-runtime::hub_v1<br/>build_v3_hub_req_target_06_from_v3_hub_req_execution_05<br/><small>routecodex-v3-runtime/src/hub_v1/req_target_06_resolved.rs</small>"]
    c_43_v3_openai_chat_relay_controlled_runtime_8["v3-runtime::hub_v1<br/>build_v3_hub_req_outbound_07_from_v3_hub_req_target_06<br/><small>routecodex-v3-runtime/src/hub_v1/req_outbound_07_provider_semantic.rs</small>"]
    c_43_v3_openai_chat_relay_controlled_runtime_9["v3-runtime::hub_v1<br/>build_provider_req_compat_06_from_v3_hub_req_outbound_07<br/><small>routecodex-v3-runtime/src/hub_v1/provider_req_compat_06_provider_compat.rs</small>"]
    c_43_v3_openai_chat_relay_controlled_runtime_10["v3-runtime::hub_v1<br/>build_v3_provider_req_outbound_08_wire_from_compat_06<br/><small>routecodex-v3-runtime/src/hub_v1/provider_req_outbound_08_wire_payload.rs</small>"]
    c_43_v3_openai_chat_relay_controlled_runtime_11["v3-runtime::hub_v1<br/>run_v3_relay_request_outbound_graph<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_runtime_core.rs</small>"]
    c_43_v3_openai_chat_relay_controlled_runtime_12["v3-runtime::hub_v1<br/>construct_provider_transport_request<br/><small>routecodex-v3-runtime/src/hub_v1/provider_compat_shared.rs</small>"]
    c_43_v3_openai_chat_relay_controlled_runtime_14["v3-runtime::hub_v1<br/>project_json_response<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/openai_chat/openai_chat_relay_runtime.rs</small>"]
    c_43_v3_openai_chat_relay_controlled_runtime_15["v3-runtime::hub_v1<br/>build_provider_resp_compat_02_from_v3_provider_resp_inbound_01<br/><small>routecodex-v3-runtime/src/hub_v1/provider_resp_compat_02_provider_compat.rs</small>"]
    c_43_v3_openai_chat_relay_controlled_runtime_16["v3-runtime::hub_v1<br/>build_v3_hub_resp_inbound_02_from_provider_resp_compat_02<br/><small>routecodex-v3-runtime/src/hub_v1/resp_inbound_02_normalized.rs</small>"]
    c_43_v3_openai_chat_relay_controlled_runtime_17["v3-runtime::hub_v1<br/>V3HubRelayResponseHookRegistry::govern<br/><small>routecodex-v3-runtime/src/hub_v1/resp_chat_process_03_governed.rs</small>"]
    c_43_v3_openai_chat_relay_controlled_runtime_18["v3-runtime::hub_v1<br/>run_v3_relay_response_json_graph<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_runtime_core.rs</small>"]
    c_43_v3_openai_chat_relay_controlled_runtime_19["v3-runtime::hub_v1<br/>InverseProjectClientResponseOperator::new<br/><small>routecodex-v3-runtime/src/hub_v1/resp_outbound_05_client_semantic.rs</small>"]
    c_43_v3_openai_chat_relay_controlled_runtime_23["v3-runtime::hub_v1<br/>execute_v3_openai_chat_relay_runtime_with_default_transport_provider_health_and_handoff<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/openai_chat/openai_chat_relay_runtime.rs</small>"]
    c_43_v3_openai_chat_relay_controlled_runtime_24["v3-runtime::hub_v1<br/>execute_v3_openai_chat_relay_runtime_inner<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/openai_chat/openai_chat_relay_runtime.rs</small>"]
    c_43_v3_openai_chat_relay_controlled_runtime_25["v3-runtime::hub_v1<br/>execute_v3_relay_runtime_core<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_runtime_core.rs</small>"]
  end
  subgraph c_43_v3_openai_chat_relay_controlled_runtime_m_v3_server["v3-server"]
    c_43_v3_openai_chat_relay_controlled_runtime_0["v3-server<br/>execute_v3_non_responses_protocol_branch<br/><small>routecodex-v3-server/src/handlers/non_responses.rs</small>"]
    c_43_v3_openai_chat_relay_controlled_runtime_20["v3-server<br/>openai_chat_relay_output_response<br/><small>routecodex-v3-server/src/executors.rs</small>"]
    c_43_v3_openai_chat_relay_controlled_runtime_21["v3-server<br/>v3_client_sse_body<br/><small>routecodex-v3-server/src/frame_builders.rs</small>"]
    c_43_v3_openai_chat_relay_controlled_runtime_22["v3-server<br/>execute_v3_openai_chat_direct_server_outcome<br/><small>routecodex-v3-server/src/executors.rs</small>"]
  end
  c_43_v3_openai_chat_relay_controlled_runtime_0 -->|v3-openai-chat-relay-01<br/>V3OpenAiChatRelayRuntimeInput → V3HubReqInbound01ClientRaw| c_43_v3_openai_chat_relay_controlled_runtime_1
  c_43_v3_openai_chat_relay_controlled_runtime_2 -->|v3-openai-chat-relay-02<br/>V3HubReqInbound01ClientRaw → V3HubReqInbound02Normalized| c_43_v3_openai_chat_relay_controlled_runtime_3
  c_43_v3_openai_chat_relay_controlled_runtime_4 -->|v3-openai-chat-relay-03<br/>V3HubReqInbound02Normalized → V3HubReqChatProcess04Governed| c_43_v3_openai_chat_relay_controlled_runtime_5
  c_43_v3_openai_chat_relay_controlled_runtime_2 -->|v3-openai-chat-relay-05<br/>V3HubReqChatProcess04Governed → V3HubReqExecution05Planned| c_43_v3_openai_chat_relay_controlled_runtime_6
  c_43_v3_openai_chat_relay_controlled_runtime_2 -->|v3-openai-chat-relay-06<br/>V3HubReqExecution05Planned → V3HubReqTarget06Resolved| c_43_v3_openai_chat_relay_controlled_runtime_7
  c_43_v3_openai_chat_relay_controlled_runtime_2 -->|v3-openai-chat-relay-07<br/>V3HubReqTarget06Resolved → V3HubReqOutbound07ProviderSemantic| c_43_v3_openai_chat_relay_controlled_runtime_8
  c_43_v3_openai_chat_relay_controlled_runtime_2 -->|v3-openai-chat-relay-08<br/>V3HubReqOutbound07ProviderSemantic → ProviderReqCompat06ProviderCompat| c_43_v3_openai_chat_relay_controlled_runtime_9
  c_43_v3_openai_chat_relay_controlled_runtime_2 -->|v3-openai-chat-relay-09<br/>ProviderReqCompat06ProviderCompat → V3ProviderReqOutbound08WirePayload| c_43_v3_openai_chat_relay_controlled_runtime_10
  c_43_v3_openai_chat_relay_controlled_runtime_11 -->|v3-openai-chat-relay-10<br/>V3ProviderReqOutbound08WirePayload → V3ProviderReqOutbound09TransportRequest| c_43_v3_openai_chat_relay_controlled_runtime_12
  c_43_v3_openai_chat_relay_controlled_runtime_2 -->|v3-openai-chat-relay-11<br/>V3ProviderReqOutbound09TransportRequest → V3ProviderRespInbound01Raw| c_43_v3_openai_chat_relay_controlled_runtime_13
  c_43_v3_openai_chat_relay_controlled_runtime_14 -->|v3-openai-chat-relay-12<br/>V3ProviderRespInbound01Raw → ProviderRespCompat02ProviderCompat| c_43_v3_openai_chat_relay_controlled_runtime_15
  c_43_v3_openai_chat_relay_controlled_runtime_14 -->|v3-openai-chat-relay-13<br/>ProviderRespCompat02ProviderCompat → V3HubRespInbound02Normalized| c_43_v3_openai_chat_relay_controlled_runtime_16
  c_43_v3_openai_chat_relay_controlled_runtime_14 -->|v3-openai-chat-relay-14<br/>V3HubRespInbound02Normalized → V3HubRespChatProcess03Governed| c_43_v3_openai_chat_relay_controlled_runtime_17
  c_43_v3_openai_chat_relay_controlled_runtime_18 -->|v3-openai-chat-relay-15<br/>V3HubRespChatProcess03Governed → V3HubRespOutbound05ClientSemantic| c_43_v3_openai_chat_relay_controlled_runtime_19
  c_43_v3_openai_chat_relay_controlled_runtime_20 -->|v3-openai-chat-relay-17<br/>V3HubRespOutbound05ClientSemantic → V3ServerRespOutbound06ClientFrame| c_43_v3_openai_chat_relay_controlled_runtime_21
  c_43_v3_openai_chat_relay_controlled_runtime_22 -->|v3-chat-direct-relay-handoff-01<br/>V3ResponsesProtocolRelayHandoff → V3OpenAiChatRelaySeededEntry| c_43_v3_openai_chat_relay_controlled_runtime_23
  c_43_v3_openai_chat_relay_controlled_runtime_24 -->|v3-chat-direct-relay-handoff-02<br/>V3OpenAiChatRelaySeededEntry → V3RelayRuntimeCore| c_43_v3_openai_chat_relay_controlled_runtime_25
  c_43_v3_openai_chat_relay_controlled_runtime_25 -->|v3-chat-direct-relay-handoff-03<br/>V3RelayRuntimeCore → V3RelayCapturedPlanAdmission| c_43_v3_openai_chat_relay_controlled_runtime_26
  c_43_v3_openai_chat_relay_controlled_runtime_27 -->|v3-chat-direct-relay-handoff-04<br/>V3RelayCapturedPlanAdmission → V3Target10ConcreteProviderSelected| c_43_v3_openai_chat_relay_controlled_runtime_28
```

| Step | Node edge | Status | Caller | Callee | Owner |
| --- | --- | --- | --- | --- | --- |
| `v3-openai-chat-relay-01` | `V3OpenAiChatRelayRuntimeInput` → `V3HubReqInbound01ClientRaw` | anchored | execute_v3_non_responses_protocol_branch<br/><small>routecodex-v3-server/src/handlers/non_responses.rs</small> | execute_v3_openai_chat_relay_runtime_with_active_keys<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/openai_chat/openai_chat_relay_runtime.rs</small> | `v3.openai_chat_relay_runtime_integration` |
| `v3-openai-chat-relay-02` | `V3HubReqInbound01ClientRaw` → `V3HubReqInbound02Normalized` | anchored | execute_v3_openai_chat_relay_runtime<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/openai_chat/openai_chat_relay_runtime.rs</small> | build_v3_hub_req_inbound_02_result_from_v3_hub_req_inbound_01<br/><small>routecodex-v3-runtime/src/hub_v1/req_inbound_02_normalized.rs</small> | `v3.openai_chat_relay_runtime_integration` |
| `v3-openai-chat-relay-03` | `V3HubReqInbound02Normalized` → `V3HubReqChatProcess04Governed` | anchored | V3HubRelayRequestHooks::run_from_normalized<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_request.rs</small> | build_v3_hub_req_chat_process_04_from_v3_hub_req_inbound_02<br/><small>routecodex-v3-runtime/src/hub_v1/req_chat_process_04_governed.rs</small> | `v3.openai_chat_relay_runtime_integration` |
| `v3-openai-chat-relay-05` | `V3HubReqChatProcess04Governed` → `V3HubReqExecution05Planned` | anchored | execute_v3_openai_chat_relay_runtime<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/openai_chat/openai_chat_relay_runtime.rs</small> | build_v3_hub_req_execution_05_from_v3_hub_req_chat_process_04<br/><small>routecodex-v3-runtime/src/hub_v1/req_execution_05_planned.rs</small> | `v3.openai_chat_relay_runtime_integration` |
| `v3-openai-chat-relay-06` | `V3HubReqExecution05Planned` → `V3HubReqTarget06Resolved` | anchored | execute_v3_openai_chat_relay_runtime<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/openai_chat/openai_chat_relay_runtime.rs</small> | build_v3_hub_req_target_06_from_v3_hub_req_execution_05<br/><small>routecodex-v3-runtime/src/hub_v1/req_target_06_resolved.rs</small> | `v3.openai_chat_relay_runtime_integration` |
| `v3-openai-chat-relay-07` | `V3HubReqTarget06Resolved` → `V3HubReqOutbound07ProviderSemantic` | anchored | execute_v3_openai_chat_relay_runtime<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/openai_chat/openai_chat_relay_runtime.rs</small> | build_v3_hub_req_outbound_07_from_v3_hub_req_target_06<br/><small>routecodex-v3-runtime/src/hub_v1/req_outbound_07_provider_semantic.rs</small> | `v3.openai_chat_relay_runtime_integration` |
| `v3-openai-chat-relay-08` | `V3HubReqOutbound07ProviderSemantic` → `ProviderReqCompat06ProviderCompat` | anchored | execute_v3_openai_chat_relay_runtime<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/openai_chat/openai_chat_relay_runtime.rs</small> | build_provider_req_compat_06_from_v3_hub_req_outbound_07<br/><small>routecodex-v3-runtime/src/hub_v1/provider_req_compat_06_provider_compat.rs</small> | `v3.openai_chat_relay_runtime_integration` |
| `v3-openai-chat-relay-09` | `ProviderReqCompat06ProviderCompat` → `V3ProviderReqOutbound08WirePayload` | anchored | execute_v3_openai_chat_relay_runtime<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/openai_chat/openai_chat_relay_runtime.rs</small> | build_v3_provider_req_outbound_08_wire_from_compat_06<br/><small>routecodex-v3-runtime/src/hub_v1/provider_req_outbound_08_wire_payload.rs</small> | `v3.openai_chat_relay_runtime_integration` |
| `v3-openai-chat-relay-10` | `V3ProviderReqOutbound08WirePayload` → `V3ProviderReqOutbound09TransportRequest` | anchored | run_v3_relay_request_outbound_graph<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_runtime_core.rs</small> | construct_provider_transport_request<br/><small>routecodex-v3-runtime/src/hub_v1/provider_compat_shared.rs</small> | `v3.openai_chat_relay_runtime_integration` |
| `v3-openai-chat-relay-11` | `V3ProviderReqOutbound09TransportRequest` → `V3ProviderRespInbound01Raw` | anchored | execute_v3_openai_chat_relay_runtime<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/openai_chat/openai_chat_relay_runtime.rs</small> | ResponsesTransport::send<br/><small>routecodex-v3-provider-responses/src/transport.rs</small> | `v3.openai_chat_relay_runtime_integration` |
| `v3-openai-chat-relay-12` | `V3ProviderRespInbound01Raw` → `ProviderRespCompat02ProviderCompat` | anchored | project_json_response<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/openai_chat/openai_chat_relay_runtime.rs</small> | build_provider_resp_compat_02_from_v3_provider_resp_inbound_01<br/><small>routecodex-v3-runtime/src/hub_v1/provider_resp_compat_02_provider_compat.rs</small> | `v3.openai_chat_relay_runtime_integration` |
| `v3-openai-chat-relay-13` | `ProviderRespCompat02ProviderCompat` → `V3HubRespInbound02Normalized` | anchored | project_json_response<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/openai_chat/openai_chat_relay_runtime.rs</small> | build_v3_hub_resp_inbound_02_from_provider_resp_compat_02<br/><small>routecodex-v3-runtime/src/hub_v1/resp_inbound_02_normalized.rs</small> | `v3.openai_chat_relay_runtime_integration` |
| `v3-openai-chat-relay-14` | `V3HubRespInbound02Normalized` → `V3HubRespChatProcess03Governed` | anchored | project_json_response<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/openai_chat/openai_chat_relay_runtime.rs</small> | V3HubRelayResponseHookRegistry::govern<br/><small>routecodex-v3-runtime/src/hub_v1/resp_chat_process_03_governed.rs</small> | `v3.openai_chat_relay_runtime_integration` |
| `v3-openai-chat-relay-15` | `V3HubRespChatProcess03Governed` → `V3HubRespOutbound05ClientSemantic` | anchored | run_v3_relay_response_json_graph<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_runtime_core.rs</small> | InverseProjectClientResponseOperator::new<br/><small>routecodex-v3-runtime/src/hub_v1/resp_outbound_05_client_semantic.rs</small> | `v3.openai_chat_relay_runtime_integration` |
| `v3-openai-chat-relay-17` | `V3HubRespOutbound05ClientSemantic` → `V3ServerRespOutbound06ClientFrame` | anchored | openai_chat_relay_output_response<br/><small>routecodex-v3-server/src/executors.rs</small> | v3_client_sse_body<br/><small>routecodex-v3-server/src/frame_builders.rs</small> | `v3.openai_chat_relay_runtime_integration` |
| `v3-chat-direct-relay-handoff-01` | `V3ResponsesProtocolRelayHandoff` → `V3OpenAiChatRelaySeededEntry` | anchored | execute_v3_openai_chat_direct_server_outcome<br/><small>routecodex-v3-server/src/executors.rs</small> | execute_v3_openai_chat_relay_runtime_with_default_transport_provider_health_and_handoff<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/openai_chat/openai_chat_relay_runtime.rs</small> | `v3.openai_chat_relay_runtime_integration` |
| `v3-chat-direct-relay-handoff-02` | `V3OpenAiChatRelaySeededEntry` → `V3RelayRuntimeCore` | anchored | execute_v3_openai_chat_relay_runtime_inner<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/openai_chat/openai_chat_relay_runtime.rs</small> | execute_v3_relay_runtime_core<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_runtime_core.rs</small> | `v3.relay_runtime_core` |
| `v3-chat-direct-relay-handoff-03` | `V3RelayRuntimeCore` → `V3RelayCapturedPlanAdmission` | anchored | execute_v3_relay_runtime_core<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_runtime_core.rs</small> | run_v3_plan_execution_operator_with_probes<br/><small>routecodex-v3-runtime/src/operation_runner/plan_execution.rs</small> | `v3.relay_runtime_shared` |
| `v3-chat-direct-relay-handoff-04` | `V3RelayCapturedPlanAdmission` → `V3Target10ConcreteProviderSelected` | anchored | execute_plan<br/><small>routecodex-v3-runtime/src/operation_runner/plan_execution.rs</small> | step_v3_target_planning_with_admission_sync<br/><small>routecodex-v3-runtime/src/provider_failure_runtime_policy/cooldown_rescue.rs</small> | `v3.relay_runtime_shared` |

## v3.gemini_relay.controlled_runtime

Controlled /v1beta/models/:model/generateContent Relay through the sole Hub v1 request/response lifecycle; Gemini codec and Runtime own protocol semantics while Server only transports typed JSON/SSE output.

Owner feature: `v3.gemini_relay_runtime_integration`
Manifest: `docs/architecture/manifests/v3.gemini_relay.controlled_runtime.mainline.yml`

```mermaid
flowchart TD
  subgraph c_44_v3_gemini_relay_controlled_runtime_m_v3_provider_responses["v3-provider-responses"]
    c_44_v3_gemini_relay_controlled_runtime_12["v3-provider-responses<br/>ResponsesTransport::send<br/><small>routecodex-v3-provider-responses/src/transport.rs</small>"]
  end
  subgraph c_44_v3_gemini_relay_controlled_runtime_m_v3_runtime__hub_v1["v3-runtime::hub_v1"]
    c_44_v3_gemini_relay_controlled_runtime_1["v3-runtime::hub_v1<br/>execute_v3_gemini_relay_runtime_with_active_keys<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/gemini/gemini_relay_runtime.rs</small>"]
    c_44_v3_gemini_relay_controlled_runtime_2["v3-runtime::hub_v1<br/>execute_v3_gemini_relay_runtime<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/gemini/gemini_relay_runtime.rs</small>"]
    c_44_v3_gemini_relay_controlled_runtime_3["v3-runtime::hub_v1<br/>build_v3_hub_req_inbound_02_result_from_v3_hub_req_inbound_01<br/><small>routecodex-v3-runtime/src/hub_v1/req_inbound_02_normalized.rs</small>"]
    c_44_v3_gemini_relay_controlled_runtime_4["v3-runtime::hub_v1<br/>V3HubRelayRequestHooks::run_from_normalized<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_request.rs</small>"]
    c_44_v3_gemini_relay_controlled_runtime_5["v3-runtime::hub_v1<br/>build_v3_hub_req_chat_process_04_from_v3_hub_req_inbound_02<br/><small>routecodex-v3-runtime/src/hub_v1/req_chat_process_04_governed.rs</small>"]
    c_44_v3_gemini_relay_controlled_runtime_6["v3-runtime::hub_v1<br/>build_v3_hub_req_execution_05_from_v3_hub_req_chat_process_04<br/><small>routecodex-v3-runtime/src/hub_v1/req_execution_05_planned.rs</small>"]
    c_44_v3_gemini_relay_controlled_runtime_7["v3-runtime::hub_v1<br/>build_v3_hub_req_target_06_from_v3_hub_req_execution_05<br/><small>routecodex-v3-runtime/src/hub_v1/req_target_06_resolved.rs</small>"]
    c_44_v3_gemini_relay_controlled_runtime_8["v3-runtime::hub_v1<br/>build_v3_hub_req_outbound_07_from_v3_hub_req_target_06<br/><small>routecodex-v3-runtime/src/hub_v1/req_outbound_07_provider_semantic.rs</small>"]
    c_44_v3_gemini_relay_controlled_runtime_9["v3-runtime::hub_v1<br/>build_provider_req_compat_06_from_v3_hub_req_outbound_07<br/><small>routecodex-v3-runtime/src/hub_v1/provider_req_compat_06_provider_compat.rs</small>"]
    c_44_v3_gemini_relay_controlled_runtime_10["v3-runtime::hub_v1<br/>build_v3_provider_req_outbound_08_wire_from_compat_06<br/><small>routecodex-v3-runtime/src/hub_v1/provider_req_outbound_08_wire_payload.rs</small>"]
    c_44_v3_gemini_relay_controlled_runtime_11["v3-runtime::hub_v1<br/>build_v3_gemini_transport_09<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/gemini/gemini_relay_runtime.rs</small>"]
    c_44_v3_gemini_relay_controlled_runtime_13["v3-runtime::hub_v1<br/>project_json_response<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/gemini/gemini_relay_runtime.rs</small>"]
    c_44_v3_gemini_relay_controlled_runtime_14["v3-runtime::hub_v1<br/>build_provider_resp_compat_02_from_v3_provider_resp_inbound_01<br/><small>routecodex-v3-runtime/src/hub_v1/provider_resp_compat_02_provider_compat.rs</small>"]
    c_44_v3_gemini_relay_controlled_runtime_15["v3-runtime::hub_v1<br/>build_v3_hub_resp_inbound_02_from_provider_resp_compat_02<br/><small>routecodex-v3-runtime/src/hub_v1/resp_inbound_02_normalized.rs</small>"]
    c_44_v3_gemini_relay_controlled_runtime_16["v3-runtime::hub_v1<br/>V3HubRelayResponseHookRegistry::govern<br/><small>routecodex-v3-runtime/src/hub_v1/resp_chat_process_03_governed.rs</small>"]
    c_44_v3_gemini_relay_controlled_runtime_17["v3-runtime::hub_v1<br/>run_v3_relay_response_json_graph<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_runtime_core.rs</small>"]
    c_44_v3_gemini_relay_controlled_runtime_18["v3-runtime::hub_v1<br/>InverseProjectClientResponseOperator::new<br/><small>routecodex-v3-runtime/src/hub_v1/resp_outbound_05_client_semantic.rs</small>"]
  end
  subgraph c_44_v3_gemini_relay_controlled_runtime_m_v3_server["v3-server"]
    c_44_v3_gemini_relay_controlled_runtime_0["v3-server<br/>execute_v3_non_responses_protocol_branch<br/><small>routecodex-v3-server/src/handlers/non_responses.rs</small>"]
    c_44_v3_gemini_relay_controlled_runtime_19["v3-server<br/>gemini_relay_output_response<br/><small>routecodex-v3-server/src/executors.rs</small>"]
    c_44_v3_gemini_relay_controlled_runtime_20["v3-server<br/>v3_client_sse_body<br/><small>routecodex-v3-server/src/frame_builders.rs</small>"]
  end
  c_44_v3_gemini_relay_controlled_runtime_0 -->|v3-gemini-relay-01<br/>V3GeminiRelayRuntimeInput → V3HubReqInbound01ClientRaw| c_44_v3_gemini_relay_controlled_runtime_1
  c_44_v3_gemini_relay_controlled_runtime_2 -->|v3-gemini-relay-02<br/>V3HubReqInbound01ClientRaw → V3HubReqInbound02Normalized| c_44_v3_gemini_relay_controlled_runtime_3
  c_44_v3_gemini_relay_controlled_runtime_4 -->|v3-gemini-relay-03<br/>V3HubReqInbound02Normalized → V3HubReqChatProcess04Governed| c_44_v3_gemini_relay_controlled_runtime_5
  c_44_v3_gemini_relay_controlled_runtime_2 -->|v3-gemini-relay-05<br/>V3HubReqChatProcess04Governed → V3HubReqExecution05Planned| c_44_v3_gemini_relay_controlled_runtime_6
  c_44_v3_gemini_relay_controlled_runtime_2 -->|v3-gemini-relay-06<br/>V3HubReqExecution05Planned → V3HubReqTarget06Resolved| c_44_v3_gemini_relay_controlled_runtime_7
  c_44_v3_gemini_relay_controlled_runtime_2 -->|v3-gemini-relay-07<br/>V3HubReqTarget06Resolved → V3HubReqOutbound07ProviderSemantic| c_44_v3_gemini_relay_controlled_runtime_8
  c_44_v3_gemini_relay_controlled_runtime_2 -->|v3-gemini-relay-08<br/>V3HubReqOutbound07ProviderSemantic → ProviderReqCompat06ProviderCompat| c_44_v3_gemini_relay_controlled_runtime_9
  c_44_v3_gemini_relay_controlled_runtime_2 -->|v3-gemini-relay-09<br/>ProviderReqCompat06ProviderCompat → V3ProviderReqOutbound08WirePayload| c_44_v3_gemini_relay_controlled_runtime_10
  c_44_v3_gemini_relay_controlled_runtime_2 -->|v3-gemini-relay-10<br/>V3ProviderReqOutbound08WirePayload → V3ProviderReqOutbound09TransportRequest| c_44_v3_gemini_relay_controlled_runtime_11
  c_44_v3_gemini_relay_controlled_runtime_2 -->|v3-gemini-relay-11<br/>V3ProviderReqOutbound09TransportRequest → V3ProviderRespInbound01Raw| c_44_v3_gemini_relay_controlled_runtime_12
  c_44_v3_gemini_relay_controlled_runtime_13 -->|v3-gemini-relay-12<br/>V3ProviderRespInbound01Raw → ProviderRespCompat02ProviderCompat| c_44_v3_gemini_relay_controlled_runtime_14
  c_44_v3_gemini_relay_controlled_runtime_13 -->|v3-gemini-relay-13<br/>ProviderRespCompat02ProviderCompat → V3HubRespInbound02Normalized| c_44_v3_gemini_relay_controlled_runtime_15
  c_44_v3_gemini_relay_controlled_runtime_13 -->|v3-gemini-relay-14<br/>V3HubRespInbound02Normalized → V3HubRespChatProcess03Governed| c_44_v3_gemini_relay_controlled_runtime_16
  c_44_v3_gemini_relay_controlled_runtime_17 -->|v3-gemini-relay-15<br/>V3HubRespChatProcess03Governed → V3HubRespOutbound05ClientSemantic| c_44_v3_gemini_relay_controlled_runtime_18
  c_44_v3_gemini_relay_controlled_runtime_19 -->|v3-gemini-relay-17<br/>V3HubRespOutbound05ClientSemantic → V3ServerRespOutbound06ClientFrame| c_44_v3_gemini_relay_controlled_runtime_20
```

| Step | Node edge | Status | Caller | Callee | Owner |
| --- | --- | --- | --- | --- | --- |
| `v3-gemini-relay-01` | `V3GeminiRelayRuntimeInput` → `V3HubReqInbound01ClientRaw` | anchored | execute_v3_non_responses_protocol_branch<br/><small>routecodex-v3-server/src/handlers/non_responses.rs</small> | execute_v3_gemini_relay_runtime_with_active_keys<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/gemini/gemini_relay_runtime.rs</small> | `v3.gemini_relay_runtime_integration` |
| `v3-gemini-relay-02` | `V3HubReqInbound01ClientRaw` → `V3HubReqInbound02Normalized` | anchored | execute_v3_gemini_relay_runtime<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/gemini/gemini_relay_runtime.rs</small> | build_v3_hub_req_inbound_02_result_from_v3_hub_req_inbound_01<br/><small>routecodex-v3-runtime/src/hub_v1/req_inbound_02_normalized.rs</small> | `v3.gemini_relay_runtime_integration` |
| `v3-gemini-relay-03` | `V3HubReqInbound02Normalized` → `V3HubReqChatProcess04Governed` | anchored | V3HubRelayRequestHooks::run_from_normalized<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_request.rs</small> | build_v3_hub_req_chat_process_04_from_v3_hub_req_inbound_02<br/><small>routecodex-v3-runtime/src/hub_v1/req_chat_process_04_governed.rs</small> | `v3.gemini_relay_runtime_integration` |
| `v3-gemini-relay-05` | `V3HubReqChatProcess04Governed` → `V3HubReqExecution05Planned` | anchored | execute_v3_gemini_relay_runtime<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/gemini/gemini_relay_runtime.rs</small> | build_v3_hub_req_execution_05_from_v3_hub_req_chat_process_04<br/><small>routecodex-v3-runtime/src/hub_v1/req_execution_05_planned.rs</small> | `v3.gemini_relay_runtime_integration` |
| `v3-gemini-relay-06` | `V3HubReqExecution05Planned` → `V3HubReqTarget06Resolved` | anchored | execute_v3_gemini_relay_runtime<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/gemini/gemini_relay_runtime.rs</small> | build_v3_hub_req_target_06_from_v3_hub_req_execution_05<br/><small>routecodex-v3-runtime/src/hub_v1/req_target_06_resolved.rs</small> | `v3.gemini_relay_runtime_integration` |
| `v3-gemini-relay-07` | `V3HubReqTarget06Resolved` → `V3HubReqOutbound07ProviderSemantic` | anchored | execute_v3_gemini_relay_runtime<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/gemini/gemini_relay_runtime.rs</small> | build_v3_hub_req_outbound_07_from_v3_hub_req_target_06<br/><small>routecodex-v3-runtime/src/hub_v1/req_outbound_07_provider_semantic.rs</small> | `v3.gemini_relay_runtime_integration` |
| `v3-gemini-relay-08` | `V3HubReqOutbound07ProviderSemantic` → `ProviderReqCompat06ProviderCompat` | anchored | execute_v3_gemini_relay_runtime<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/gemini/gemini_relay_runtime.rs</small> | build_provider_req_compat_06_from_v3_hub_req_outbound_07<br/><small>routecodex-v3-runtime/src/hub_v1/provider_req_compat_06_provider_compat.rs</small> | `v3.gemini_relay_runtime_integration` |
| `v3-gemini-relay-09` | `ProviderReqCompat06ProviderCompat` → `V3ProviderReqOutbound08WirePayload` | anchored | execute_v3_gemini_relay_runtime<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/gemini/gemini_relay_runtime.rs</small> | build_v3_provider_req_outbound_08_wire_from_compat_06<br/><small>routecodex-v3-runtime/src/hub_v1/provider_req_outbound_08_wire_payload.rs</small> | `v3.gemini_relay_runtime_integration` |
| `v3-gemini-relay-10` | `V3ProviderReqOutbound08WirePayload` → `V3ProviderReqOutbound09TransportRequest` | anchored | execute_v3_gemini_relay_runtime<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/gemini/gemini_relay_runtime.rs</small> | build_v3_gemini_transport_09<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/gemini/gemini_relay_runtime.rs</small> | `v3.gemini_relay_runtime_integration` |
| `v3-gemini-relay-11` | `V3ProviderReqOutbound09TransportRequest` → `V3ProviderRespInbound01Raw` | anchored | execute_v3_gemini_relay_runtime<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/gemini/gemini_relay_runtime.rs</small> | ResponsesTransport::send<br/><small>routecodex-v3-provider-responses/src/transport.rs</small> | `v3.gemini_relay_runtime_integration` |
| `v3-gemini-relay-12` | `V3ProviderRespInbound01Raw` → `ProviderRespCompat02ProviderCompat` | anchored | project_json_response<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/gemini/gemini_relay_runtime.rs</small> | build_provider_resp_compat_02_from_v3_provider_resp_inbound_01<br/><small>routecodex-v3-runtime/src/hub_v1/provider_resp_compat_02_provider_compat.rs</small> | `v3.gemini_relay_runtime_integration` |
| `v3-gemini-relay-13` | `ProviderRespCompat02ProviderCompat` → `V3HubRespInbound02Normalized` | anchored | project_json_response<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/gemini/gemini_relay_runtime.rs</small> | build_v3_hub_resp_inbound_02_from_provider_resp_compat_02<br/><small>routecodex-v3-runtime/src/hub_v1/resp_inbound_02_normalized.rs</small> | `v3.gemini_relay_runtime_integration` |
| `v3-gemini-relay-14` | `V3HubRespInbound02Normalized` → `V3HubRespChatProcess03Governed` | anchored | project_json_response<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/gemini/gemini_relay_runtime.rs</small> | V3HubRelayResponseHookRegistry::govern<br/><small>routecodex-v3-runtime/src/hub_v1/resp_chat_process_03_governed.rs</small> | `v3.gemini_relay_runtime_integration` |
| `v3-gemini-relay-15` | `V3HubRespChatProcess03Governed` → `V3HubRespOutbound05ClientSemantic` | anchored | run_v3_relay_response_json_graph<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_runtime_core.rs</small> | InverseProjectClientResponseOperator::new<br/><small>routecodex-v3-runtime/src/hub_v1/resp_outbound_05_client_semantic.rs</small> | `v3.gemini_relay_runtime_integration` |
| `v3-gemini-relay-17` | `V3HubRespOutbound05ClientSemantic` → `V3ServerRespOutbound06ClientFrame` | anchored | gemini_relay_output_response<br/><small>routecodex-v3-server/src/executors.rs</small> | v3_client_sse_body<br/><small>routecodex-v3-server/src/frame_builders.rs</small> | `v3.gemini_relay_runtime_integration` |

## v3.entry_protocol_registry_contract.mainline

Config compiles Hub v1 entry protocol bindings into manifest truth before Server or Runtime execution.

Owner feature: `v3.entry_protocol_registry_contract`

```mermaid
flowchart TD
  subgraph c_45_v3_entry_protocol_registry_contract_mainline_m_v3_config["v3-config"]
    c_45_v3_entry_protocol_registry_contract_mainline_0["v3-config<br/>compile_hub_v1<br/><small>routecodex-v3-config/src/validate.rs</small>"]
    c_45_v3_entry_protocol_registry_contract_mainline_1["v3-config<br/>compile_entry_protocol_bindings<br/><small>routecodex-v3-config/src/validate.rs</small>"]
    c_45_v3_entry_protocol_registry_contract_mainline_2["v3-config<br/>V3EntryProtocolBindingManifest<br/><small>routecodex-v3-config/src/types.rs</small>"]
    c_45_v3_entry_protocol_registry_contract_mainline_3["v3-config<br/>publish_v3_config_05_manifest_from_v3_config_04<br/><small>routecodex-v3-config/src/lib.rs</small>"]
  end
  c_45_v3_entry_protocol_registry_contract_mainline_0 -->|v3-entry-protocol-registry-01<br/>V3HubV1AuthoringConfig → V3EntryProtocolBindingAuthoringConfig| c_45_v3_entry_protocol_registry_contract_mainline_1
  c_45_v3_entry_protocol_registry_contract_mainline_1 -->|v3-entry-protocol-registry-02<br/>V3EntryProtocolBindingAuthoringConfig → V3EntryProtocolBindingManifest| c_45_v3_entry_protocol_registry_contract_mainline_2
  c_45_v3_entry_protocol_registry_contract_mainline_0 -->|v3-entry-protocol-registry-03<br/>V3EntryProtocolBindingManifest → V3Config05ManifestPublished| c_45_v3_entry_protocol_registry_contract_mainline_3
```

| Step | Node edge | Status | Caller | Callee | Owner |
| --- | --- | --- | --- | --- | --- |
| `v3-entry-protocol-registry-01` | `V3HubV1AuthoringConfig` → `V3EntryProtocolBindingAuthoringConfig` | anchored | compile_hub_v1<br/><small>routecodex-v3-config/src/validate.rs</small> | compile_entry_protocol_bindings<br/><small>routecodex-v3-config/src/validate.rs</small> | `v3.entry_protocol_registry_contract` |
| `v3-entry-protocol-registry-02` | `V3EntryProtocolBindingAuthoringConfig` → `V3EntryProtocolBindingManifest` | anchored | compile_entry_protocol_bindings<br/><small>routecodex-v3-config/src/validate.rs</small> | V3EntryProtocolBindingManifest<br/><small>routecodex-v3-config/src/types.rs</small> | `v3.entry_protocol_registry_contract` |
| `v3-entry-protocol-registry-03` | `V3EntryProtocolBindingManifest` → `V3Config05ManifestPublished` | anchored | compile_hub_v1<br/><small>routecodex-v3-config/src/validate.rs</small> | publish_v3_config_05_manifest_from_v3_config_04<br/><small>routecodex-v3-config/src/lib.rs</small> | `v3.entry_protocol_registry_contract` |

## v3.hub_relay.runtime_closeout

Controlled Hub Relay Runtime closeout over the fixed Req01-Req09 and Resp01-Resp06 topology. It binds JSON/SSE, Responses field parity, Responses Relay source server entry, Error01-06, and one-response-exit evidence without claiming live/P6/global cutover.

Owner feature: `v3.hub_relay_runtime_closeout`
Manifest: `docs/architecture/manifests/v3.hub_relay.runtime_closeout.mainline.yml`

```mermaid
flowchart TD
  subgraph c_46_v3_hub_relay_runtime_closeout_m_v3_provider_responses["v3-provider-responses"]
    c_46_v3_hub_relay_runtime_closeout_13["v3-provider-responses<br/>ResponsesTransport::send<br/><small>routecodex-v3-provider-responses/src/transport.rs</small>"]
  end
  subgraph c_46_v3_hub_relay_runtime_closeout_m_v3_runtime__hub_v1["v3-runtime::hub_v1"]
    c_46_v3_hub_relay_runtime_closeout_0["v3-runtime::hub_v1<br/>execute_v3_relay_runtime_core<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_runtime_core.rs</small>"]
    c_46_v3_hub_relay_runtime_closeout_1["v3-runtime::hub_v1<br/>run_v3_anthropic_relay_runtime_req_inbound<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/anthropic/anthropic_relay_hooks.rs</small>"]
    c_46_v3_hub_relay_runtime_closeout_2["v3-runtime::hub_v1<br/>V3HubRelayRequestHooks::run_from_normalized<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_request.rs</small>"]
    c_46_v3_hub_relay_runtime_closeout_3["v3-runtime::hub_v1<br/>build_v3_hub_req_chat_process_04_from_v3_hub_req_inbound_02<br/><small>routecodex-v3-runtime/src/hub_v1/req_chat_process_04_governed.rs</small>"]
    c_46_v3_hub_relay_runtime_closeout_4["v3-runtime::hub_v1<br/>build_v3_hub_req_execution_05_from_v3_hub_req_chat_process_04<br/><small>routecodex-v3-runtime/src/hub_v1/req_execution_05_planned.rs</small>"]
    c_46_v3_hub_relay_runtime_closeout_5["v3-runtime::hub_v1<br/>build_v3_hub_req_target_06_from_v3_hub_req_execution_05<br/><small>routecodex-v3-runtime/src/hub_v1/req_target_06_resolved.rs</small>"]
    c_46_v3_hub_relay_runtime_closeout_6["v3-runtime::hub_v1<br/>build_v3_hub_req_outbound_07_from_v3_hub_req_target_06<br/><small>routecodex-v3-runtime/src/hub_v1/req_outbound_07_provider_semantic.rs</small>"]
    c_46_v3_hub_relay_runtime_closeout_7["v3-runtime::hub_v1<br/>build_provider_req_compat_06_from_v3_hub_req_outbound_07<br/><small>routecodex-v3-runtime/src/hub_v1/provider_req_compat_06_provider_compat.rs</small>"]
    c_46_v3_hub_relay_runtime_closeout_8["v3-runtime::hub_v1<br/>build_v3_provider_req_outbound_08_wire_from_compat_06<br/><small>routecodex-v3-runtime/src/hub_v1/provider_req_outbound_08_wire_payload.rs</small>"]
    c_46_v3_hub_relay_runtime_closeout_9["v3-runtime::hub_v1<br/>run_v3_relay_request_outbound_graph<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_runtime_core.rs</small>"]
    c_46_v3_hub_relay_runtime_closeout_10["v3-runtime::hub_v1<br/>construct_provider_transport_request<br/><small>routecodex-v3-runtime/src/hub_v1/provider_compat_shared.rs</small>"]
    c_46_v3_hub_relay_runtime_closeout_11["v3-runtime::hub_v1<br/>execute_v3_responses_relay_runtime_inner<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_relay_runtime_inner.rs</small>"]
    c_46_v3_hub_relay_runtime_closeout_12["v3-runtime::hub_v1<br/>validate_v3_responses_relay_provider_request_transport_intent<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_relay_runtime.rs</small>"]
    c_46_v3_hub_relay_runtime_closeout_14["v3-runtime::hub_v1<br/>build_provider_resp_compat_02_from_v3_provider_resp_inbound_01<br/><small>routecodex-v3-runtime/src/hub_v1/provider_resp_compat_02_provider_compat.rs</small>"]
    c_46_v3_hub_relay_runtime_closeout_15["v3-runtime::hub_v1<br/>build_v3_hub_resp_inbound_02_from_provider_resp_compat_02<br/><small>routecodex-v3-runtime/src/hub_v1/resp_inbound_02_normalized.rs</small>"]
    c_46_v3_hub_relay_runtime_closeout_16["v3-runtime::hub_v1<br/>V3HubRelayResponseHookRegistry::govern<br/><small>routecodex-v3-runtime/src/hub_v1/resp_chat_process_03_governed.rs</small>"]
    c_46_v3_hub_relay_runtime_closeout_17["v3-runtime::hub_v1<br/>run_v3_relay_response_json_graph<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_runtime_core.rs</small>"]
    c_46_v3_hub_relay_runtime_closeout_18["v3-runtime::hub_v1<br/>InverseProjectClientResponseOperator::new<br/><small>routecodex-v3-runtime/src/hub_v1/resp_outbound_05_client_semantic.rs</small>"]
    c_46_v3_hub_relay_runtime_closeout_19["v3-runtime::hub_v1<br/>FrameCommittedClientResponseJsonOperator::new<br/><small>routecodex-v3-runtime/src/hub_v1/server_resp_outbound_06_client_frame.rs</small>"]
  end
  c_46_v3_hub_relay_runtime_closeout_0 -->|v3-hub-relay-closeout-01<br/>V3HubReqInbound01ClientRaw → V3HubReqInbound02Normalized| c_46_v3_hub_relay_runtime_closeout_1
  c_46_v3_hub_relay_runtime_closeout_2 -->|v3-hub-relay-closeout-02<br/>V3HubReqInbound02Normalized → V3HubReqChatProcess04Governed| c_46_v3_hub_relay_runtime_closeout_3
  c_46_v3_hub_relay_runtime_closeout_0 -->|v3-hub-relay-closeout-03<br/>V3HubReqChatProcess04Governed → V3HubReqExecution05Planned| c_46_v3_hub_relay_runtime_closeout_4
  c_46_v3_hub_relay_runtime_closeout_0 -->|v3-hub-relay-closeout-04<br/>V3HubReqExecution05Planned → V3HubReqTarget06Resolved| c_46_v3_hub_relay_runtime_closeout_5
  c_46_v3_hub_relay_runtime_closeout_0 -->|v3-hub-relay-closeout-05<br/>V3HubReqTarget06Resolved → V3HubReqOutbound07ProviderSemantic| c_46_v3_hub_relay_runtime_closeout_6
  c_46_v3_hub_relay_runtime_closeout_0 -->|v3-hub-relay-closeout-06<br/>V3HubReqOutbound07ProviderSemantic → ProviderReqCompat06ProviderCompat| c_46_v3_hub_relay_runtime_closeout_7
  c_46_v3_hub_relay_runtime_closeout_0 -->|v3-hub-relay-closeout-07<br/>ProviderReqCompat06ProviderCompat → V3ProviderReqOutbound08WirePayload| c_46_v3_hub_relay_runtime_closeout_8
  c_46_v3_hub_relay_runtime_closeout_9 -->|v3-hub-relay-closeout-08<br/>V3ProviderReqOutbound08WirePayload → V3ProviderReqOutbound09TransportRequest| c_46_v3_hub_relay_runtime_closeout_10
  c_46_v3_hub_relay_runtime_closeout_11 -->|v3-responses-relay-transport-intent-guard-01<br/>V3ProviderReqOutbound08WirePayload → V3ProviderReqOutbound09TransportRequest| c_46_v3_hub_relay_runtime_closeout_12
  c_46_v3_hub_relay_runtime_closeout_0 -->|v3-hub-relay-closeout-09<br/>V3ProviderReqOutbound09TransportRequest → V3ProviderRespInbound01Raw| c_46_v3_hub_relay_runtime_closeout_13
  c_46_v3_hub_relay_runtime_closeout_0 -->|v3-hub-relay-closeout-10<br/>V3ProviderRespInbound01Raw → ProviderRespCompat02ProviderCompat| c_46_v3_hub_relay_runtime_closeout_14
  c_46_v3_hub_relay_runtime_closeout_0 -->|v3-hub-relay-closeout-11<br/>ProviderRespCompat02ProviderCompat → V3HubRespInbound02Normalized| c_46_v3_hub_relay_runtime_closeout_15
  c_46_v3_hub_relay_runtime_closeout_0 -->|v3-hub-relay-closeout-12<br/>V3HubRespInbound02Normalized → V3HubRespChatProcess03Governed| c_46_v3_hub_relay_runtime_closeout_16
  c_46_v3_hub_relay_runtime_closeout_17 -->|v3-hub-relay-closeout-13<br/>V3HubRespChatProcess03Governed → V3HubRespOutbound05ClientSemantic| c_46_v3_hub_relay_runtime_closeout_18
  c_46_v3_hub_relay_runtime_closeout_17 -->|v3-hub-relay-closeout-14<br/>V3HubRespOutbound05ClientSemantic → V3ServerRespOutbound06ClientFrame| c_46_v3_hub_relay_runtime_closeout_19
```

| Step | Node edge | Status | Caller | Callee | Owner |
| --- | --- | --- | --- | --- | --- |
| `v3-hub-relay-closeout-01` | `V3HubReqInbound01ClientRaw` → `V3HubReqInbound02Normalized` | anchored | execute_v3_relay_runtime_core<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_runtime_core.rs</small> | run_v3_anthropic_relay_runtime_req_inbound<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/anthropic/anthropic_relay_hooks.rs</small> | `v3.hub_relay_runtime_closeout` |
| `v3-hub-relay-closeout-02` | `V3HubReqInbound02Normalized` → `V3HubReqChatProcess04Governed` | anchored | V3HubRelayRequestHooks::run_from_normalized<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_request.rs</small> | build_v3_hub_req_chat_process_04_from_v3_hub_req_inbound_02<br/><small>routecodex-v3-runtime/src/hub_v1/req_chat_process_04_governed.rs</small> | `v3.hub_relay_runtime_closeout` |
| `v3-hub-relay-closeout-03` | `V3HubReqChatProcess04Governed` → `V3HubReqExecution05Planned` | anchored | execute_v3_relay_runtime_core<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_runtime_core.rs</small> | build_v3_hub_req_execution_05_from_v3_hub_req_chat_process_04<br/><small>routecodex-v3-runtime/src/hub_v1/req_execution_05_planned.rs</small> | `v3.hub_relay_runtime_closeout` |
| `v3-hub-relay-closeout-04` | `V3HubReqExecution05Planned` → `V3HubReqTarget06Resolved` | anchored | execute_v3_relay_runtime_core<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_runtime_core.rs</small> | build_v3_hub_req_target_06_from_v3_hub_req_execution_05<br/><small>routecodex-v3-runtime/src/hub_v1/req_target_06_resolved.rs</small> | `v3.hub_relay_runtime_closeout` |
| `v3-hub-relay-closeout-05` | `V3HubReqTarget06Resolved` → `V3HubReqOutbound07ProviderSemantic` | anchored | execute_v3_relay_runtime_core<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_runtime_core.rs</small> | build_v3_hub_req_outbound_07_from_v3_hub_req_target_06<br/><small>routecodex-v3-runtime/src/hub_v1/req_outbound_07_provider_semantic.rs</small> | `v3.hub_relay_runtime_closeout` |
| `v3-hub-relay-closeout-06` | `V3HubReqOutbound07ProviderSemantic` → `ProviderReqCompat06ProviderCompat` | anchored | execute_v3_relay_runtime_core<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_runtime_core.rs</small> | build_provider_req_compat_06_from_v3_hub_req_outbound_07<br/><small>routecodex-v3-runtime/src/hub_v1/provider_req_compat_06_provider_compat.rs</small> | `v3.hub_relay_runtime_closeout` |
| `v3-hub-relay-closeout-07` | `ProviderReqCompat06ProviderCompat` → `V3ProviderReqOutbound08WirePayload` | anchored | execute_v3_relay_runtime_core<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_runtime_core.rs</small> | build_v3_provider_req_outbound_08_wire_from_compat_06<br/><small>routecodex-v3-runtime/src/hub_v1/provider_req_outbound_08_wire_payload.rs</small> | `v3.hub_relay_runtime_closeout` |
| `v3-hub-relay-closeout-08` | `V3ProviderReqOutbound08WirePayload` → `V3ProviderReqOutbound09TransportRequest` | anchored | run_v3_relay_request_outbound_graph<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_runtime_core.rs</small> | construct_provider_transport_request<br/><small>routecodex-v3-runtime/src/hub_v1/provider_compat_shared.rs</small> | `v3.hub_relay_runtime_closeout` |
| `v3-responses-relay-transport-intent-guard-01` | `V3ProviderReqOutbound08WirePayload` → `V3ProviderReqOutbound09TransportRequest` | anchored | execute_v3_responses_relay_runtime_inner<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_relay_runtime_inner.rs</small> | validate_v3_responses_relay_provider_request_transport_intent<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_relay_runtime.rs</small> | `v3.hub_relay_runtime_closeout` |
| `v3-hub-relay-closeout-09` | `V3ProviderReqOutbound09TransportRequest` → `V3ProviderRespInbound01Raw` | anchored | execute_v3_relay_runtime_core<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_runtime_core.rs</small> | ResponsesTransport::send<br/><small>routecodex-v3-provider-responses/src/transport.rs</small> | `v3.hub_relay_runtime_closeout` |
| `v3-hub-relay-closeout-10` | `V3ProviderRespInbound01Raw` → `ProviderRespCompat02ProviderCompat` | anchored | execute_v3_relay_runtime_core<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_runtime_core.rs</small> | build_provider_resp_compat_02_from_v3_provider_resp_inbound_01<br/><small>routecodex-v3-runtime/src/hub_v1/provider_resp_compat_02_provider_compat.rs</small> | `v3.hub_relay_runtime_closeout` |
| `v3-hub-relay-closeout-11` | `ProviderRespCompat02ProviderCompat` → `V3HubRespInbound02Normalized` | anchored | execute_v3_relay_runtime_core<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_runtime_core.rs</small> | build_v3_hub_resp_inbound_02_from_provider_resp_compat_02<br/><small>routecodex-v3-runtime/src/hub_v1/resp_inbound_02_normalized.rs</small> | `v3.hub_relay_runtime_closeout` |
| `v3-hub-relay-closeout-12` | `V3HubRespInbound02Normalized` → `V3HubRespChatProcess03Governed` | anchored | execute_v3_relay_runtime_core<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_runtime_core.rs</small> | V3HubRelayResponseHookRegistry::govern<br/><small>routecodex-v3-runtime/src/hub_v1/resp_chat_process_03_governed.rs</small> | `v3.hub_relay_runtime_closeout` |
| `v3-hub-relay-closeout-13` | `V3HubRespChatProcess03Governed` → `V3HubRespOutbound05ClientSemantic` | anchored | run_v3_relay_response_json_graph<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_runtime_core.rs</small> | InverseProjectClientResponseOperator::new<br/><small>routecodex-v3-runtime/src/hub_v1/resp_outbound_05_client_semantic.rs</small> | `v3.hub_relay_runtime_closeout` |
| `v3-hub-relay-closeout-14` | `V3HubRespOutbound05ClientSemantic` → `V3ServerRespOutbound06ClientFrame` | anchored | run_v3_relay_response_json_graph<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_runtime_core.rs</small> | FrameCommittedClientResponseJsonOperator::new<br/><small>routecodex-v3-runtime/src/hub_v1/server_resp_outbound_06_client_frame.rs</small> | `v3.hub_relay_runtime_closeout` |

## v3.hub_relay.response_failure_entry

Resp03 provider response governance failure enters the typed Error01 source builder before policy classification and client projection.

Owner feature: `v3.hub_relay_runtime_closeout`
Manifest: `docs/architecture/manifests/v3.hub_relay.runtime_closeout.mainline.yml`

```mermaid
flowchart TD
  subgraph c_47_v3_hub_relay_response_failure_entry_m_v3_error["v3-error"]
    c_47_v3_hub_relay_response_failure_entry_1["v3-error<br/>build_v3_error_01_source_raised_external<br/><small>routecodex-v3-error/src/lib.rs</small>"]
  end
  subgraph c_47_v3_hub_relay_response_failure_entry_m_v3_runtime["v3-runtime"]
    c_47_v3_hub_relay_response_failure_entry_0["v3-runtime<br/>build_v3_relay_provider_attempt_source<br/><small>routecodex-v3-runtime/src/provider_failure_runtime_policy.rs</small>"]
  end
  c_47_v3_hub_relay_response_failure_entry_0 -->|v3-hub-relay-response-failure-01<br/>V3HubRespChatProcess03Governed → V3Error01SourceRaised| c_47_v3_hub_relay_response_failure_entry_1
```

| Step | Node edge | Status | Caller | Callee | Owner |
| --- | --- | --- | --- | --- | --- |
| `v3-hub-relay-response-failure-01` | `V3HubRespChatProcess03Governed` → `V3Error01SourceRaised` | anchored | build_v3_relay_provider_attempt_source<br/><small>routecodex-v3-runtime/src/provider_failure_runtime_policy.rs</small> | build_v3_error_01_source_raised_external<br/><small>routecodex-v3-error/src/lib.rs</small> | `v3.hub_relay_runtime_closeout` |

## v3.responses_provider_event.gemini_materialization

Fully buffer Gemini provider SSE before adjacent Resp02 normalization and the existing Responses client projection.

Owner feature: `v3.hub_relay_runtime_closeout`

```mermaid
flowchart TD
  subgraph c_48_v3_responses_provider_event_gemini_materialization_m_v3_runtime__hub_v1["v3-runtime::hub_v1"]
    c_48_v3_responses_provider_event_gemini_materialization_0["v3-runtime::hub_v1<br/>build_v3_hub_resp_inbound_02_from_provider_stream_events_for_protocol_with_context<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_relay_runtime/provider_stream_materialization.rs</small>"]
    c_48_v3_responses_provider_event_gemini_materialization_1["v3-runtime::hub_v1<br/>materialize_gemini_provider_events<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_relay_runtime/provider_stream_materialization.rs</small>"]
  end
  c_48_v3_responses_provider_event_gemini_materialization_0 -->|v3-gemini-provider-event-materialization-01<br/>V3ProviderRespInbound01Raw → V3HubRespInbound02Normalized| c_48_v3_responses_provider_event_gemini_materialization_1
```

| Step | Node edge | Status | Caller | Callee | Owner |
| --- | --- | --- | --- | --- | --- |
| `v3-gemini-provider-event-materialization-01` | `V3ProviderRespInbound01Raw` → `V3HubRespInbound02Normalized` | anchored | build_v3_hub_resp_inbound_02_from_provider_stream_events_for_protocol_with_context<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_relay_runtime/provider_stream_materialization.rs</small> | materialize_gemini_provider_events<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_relay_runtime/provider_stream_materialization.rs</small> | `v3.hub_relay_runtime_closeout` |

## v3.responses_provider_event.terminal_merge

Responses provider-event terminal merge matches call-bearing output by call_id, preserves terminal truth, and backfills only stream fields absent from response.completed.

Owner feature: `v3.hub_relay_runtime_closeout`
Manifest: `docs/architecture/manifests/v3.responses_provider_event_terminal_merge.mainline.yml`

```mermaid
flowchart TD
  subgraph c_49_v3_responses_provider_event_terminal_merge_m_v3_runtime__hub_v1["v3-runtime::hub_v1"]
    c_49_v3_responses_provider_event_terminal_merge_0["v3-runtime::hub_v1<br/>observe_v3_runtime_responses_sse_transport_chunk_typed_with_hook<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_relay_runtime/responses_provider_event_codec.rs</small>"]
    c_49_v3_responses_provider_event_terminal_merge_1["v3-runtime::hub_v1<br/>build_typed_responses_terminal_response<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_relay_runtime/responses_provider_event_codec.rs</small>"]
  end
  c_49_v3_responses_provider_event_terminal_merge_0 -->|v3-responses-provider-event-terminal-merge-01<br/>V3ProviderResponsesEventCodec → V3ProviderResponsesTerminalOrFailureObserved| c_49_v3_responses_provider_event_terminal_merge_1
```

| Step | Node edge | Status | Caller | Callee | Owner |
| --- | --- | --- | --- | --- | --- |
| `v3-responses-provider-event-terminal-merge-01` | `V3ProviderResponsesEventCodec` → `V3ProviderResponsesTerminalOrFailureObserved` | anchored | observe_v3_runtime_responses_sse_transport_chunk_typed_with_hook<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_relay_runtime/responses_provider_event_codec.rs</small> | build_typed_responses_terminal_response<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_relay_runtime/responses_provider_event_codec.rs</small> | `v3.hub_relay_runtime_closeout` |

## v3.sse.transport_boundary

V3 SSE is a transport-only edge: provider bytes become opaque validated SSE frames in routecodex-v3-sse, protocol semantics are handled by provider/protocol codecs, and server output only hands finalized client stream bytes to Body::from_stream.

Owner feature: `v3.sse_transport_core_independent`
Manifest: `docs/architecture/manifests/v3.sse.protocol_codec_projection.mainline.yml`

```mermaid
flowchart TD
  subgraph c_50_v3_sse_transport_boundary_m_routecodex_v3_sse["routecodex-v3-sse"]
    c_50_v3_sse_transport_boundary_0["routecodex-v3-sse<br/>SseIncrementalDecoder::push<br/><small>routecodex-v3-sse/src/lib.rs</small>"]
    c_50_v3_sse_transport_boundary_1["routecodex-v3-sse<br/>build_v3_sse_transport_in_02_from_fields<br/><small>routecodex-v3-sse/src/lib.rs</small>"]
    c_50_v3_sse_transport_boundary_2["routecodex-v3-sse<br/>build_v3_sse_transport_in_03_from_v3_sse_transport_in_02<br/><small>routecodex-v3-sse/src/lib.rs</small>"]
    c_50_v3_sse_transport_boundary_4["routecodex-v3-sse<br/>build_v3_sse_transport_out_04_from_v3_sse_transport_in_03<br/><small>routecodex-v3-sse/src/lib.rs</small>"]
  end
  subgraph c_50_v3_sse_transport_boundary_m_v3_provider_responses["v3-provider-responses"]
    c_50_v3_sse_transport_boundary_3["v3-provider-responses<br/>validated_sse_stream<br/><small>routecodex-v3-provider-responses/src/shared.rs</small>"]
  end
  subgraph c_50_v3_sse_transport_boundary_m_v3_server["v3-server"]
    c_50_v3_sse_transport_boundary_5["v3-server<br/>responses_relay_output_response<br/><small>routecodex-v3-server/src/executors.rs</small>"]
    c_50_v3_sse_transport_boundary_6["v3-server<br/>v3_client_sse_body<br/><small>routecodex-v3-server/src/frame_builders.rs</small>"]
  end
  c_50_v3_sse_transport_boundary_0 -->|v3-sse-transport-01<br/>V3SseTransportIn01RawChunk → V3SseTransportIn02DecodedFrame| c_50_v3_sse_transport_boundary_1
  c_50_v3_sse_transport_boundary_0 -->|v3-sse-transport-02<br/>V3SseTransportIn02DecodedFrame → V3SseTransportIn03ValidatedFrameStream| c_50_v3_sse_transport_boundary_2
  c_50_v3_sse_transport_boundary_3 -->|v3-sse-transport-03<br/>V3SseTransportIn03ValidatedFrameStream → V3SseTransportOut04EncodedChunk| c_50_v3_sse_transport_boundary_4
  c_50_v3_sse_transport_boundary_5 -->|v3-sse-server-frame-04<br/>V3HubRespOutbound05ClientSemantic → V3ServerRespOutbound06ClientFrame| c_50_v3_sse_transport_boundary_6
```

| Step | Node edge | Status | Caller | Callee | Owner |
| --- | --- | --- | --- | --- | --- |
| `v3-sse-transport-01` | `V3SseTransportIn01RawChunk` → `V3SseTransportIn02DecodedFrame` | anchored | SseIncrementalDecoder::push<br/><small>routecodex-v3-sse/src/lib.rs</small> | build_v3_sse_transport_in_02_from_fields<br/><small>routecodex-v3-sse/src/lib.rs</small> | `v3.sse_transport_core_independent` |
| `v3-sse-transport-02` | `V3SseTransportIn02DecodedFrame` → `V3SseTransportIn03ValidatedFrameStream` | anchored | SseIncrementalDecoder::push<br/><small>routecodex-v3-sse/src/lib.rs</small> | build_v3_sse_transport_in_03_from_v3_sse_transport_in_02<br/><small>routecodex-v3-sse/src/lib.rs</small> | `v3.sse_transport_core_independent` |
| `v3-sse-transport-03` | `V3SseTransportIn03ValidatedFrameStream` → `V3SseTransportOut04EncodedChunk` | anchored | validated_sse_stream<br/><small>routecodex-v3-provider-responses/src/shared.rs</small> | build_v3_sse_transport_out_04_from_v3_sse_transport_in_03<br/><small>routecodex-v3-sse/src/lib.rs</small> | `v3.sse_transport_core_independent` |
| `v3-sse-server-frame-04` | `V3HubRespOutbound05ClientSemantic` → `V3ServerRespOutbound06ClientFrame` | anchored | responses_relay_output_response<br/><small>routecodex-v3-server/src/executors.rs</small> | v3_client_sse_body<br/><small>routecodex-v3-server/src/frame_builders.rs</small> | `v3.sse_transport_core_independent` |

## v3.protocol_conversion.gemini_standard_bridge

Gemini helper bindings on existing Req07, Resp02 and Resp03 stages; no new execution path, runtime node or client SSE implementation.

Owner feature: `v3.protocol_conversion_field_parity`

```mermaid
flowchart TD
  subgraph c_51_v3_protocol_conversion_gemini_standard_bridge_m_v3_runtime__hub_v1["v3-runtime::hub_v1"]
    c_51_v3_protocol_conversion_gemini_standard_bridge_0["v3-runtime::hub_v1<br/>project_gemini_compatible_fields_inner<br/><small>routecodex-v3-runtime/src/hub_v1/operators/outbound_format/request_outbound_gemini.rs</small>"]
    c_51_v3_protocol_conversion_gemini_standard_bridge_1["v3-runtime::hub_v1<br/>project_gemini_chat_request<br/><small>routecodex-v3-runtime/src/hub_v1/operators/outbound_format/request_outbound_gemini.rs</small>"]
    c_51_v3_protocol_conversion_gemini_standard_bridge_2["v3-runtime::hub_v1<br/>normalize_gemini_business_response<br/><small>routecodex-v3-runtime/src/hub_v1/resp_inbound_02_normalized.rs</small>"]
    c_51_v3_protocol_conversion_gemini_standard_bridge_3["v3-runtime::hub_v1<br/>project_gemini_response<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/gemini/gemini_responses_codec.rs</small>"]
    c_51_v3_protocol_conversion_gemini_standard_bridge_4["v3-runtime::hub_v1<br/>run_json_response_hooks<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_relay_json_hooks.rs</small>"]
    c_51_v3_protocol_conversion_gemini_standard_bridge_5["v3-runtime::hub_v1<br/>restore_gemini_tool_kinds<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/gemini/gemini_responses_codec.rs</small>"]
  end
  c_51_v3_protocol_conversion_gemini_standard_bridge_0 -->|v3-protocol-field-parity-gemini-request-01<br/>V3HubReqOutbound07ProviderSemantic → ProviderReqCompat06ProviderCompat| c_51_v3_protocol_conversion_gemini_standard_bridge_1
  c_51_v3_protocol_conversion_gemini_standard_bridge_2 -->|v3-protocol-field-parity-gemini-response-01<br/>ProviderRespCompat02ProviderCompat → V3HubRespInbound02Normalized| c_51_v3_protocol_conversion_gemini_standard_bridge_3
  c_51_v3_protocol_conversion_gemini_standard_bridge_4 -->|v3-protocol-field-parity-attempt-inverse-01<br/>V3HubRespInbound02Normalized → V3HubRespChatProcess03Governed| c_51_v3_protocol_conversion_gemini_standard_bridge_5
```

| Step | Node edge | Status | Caller | Callee | Owner |
| --- | --- | --- | --- | --- | --- |
| `v3-protocol-field-parity-gemini-request-01` | `V3HubReqOutbound07ProviderSemantic` → `ProviderReqCompat06ProviderCompat` | anchored | project_gemini_compatible_fields_inner<br/><small>routecodex-v3-runtime/src/hub_v1/operators/outbound_format/request_outbound_gemini.rs</small> | project_gemini_chat_request<br/><small>routecodex-v3-runtime/src/hub_v1/operators/outbound_format/request_outbound_gemini.rs</small> | `v3.protocol_conversion_field_parity` |
| `v3-protocol-field-parity-gemini-response-01` | `ProviderRespCompat02ProviderCompat` → `V3HubRespInbound02Normalized` | anchored | normalize_gemini_business_response<br/><small>routecodex-v3-runtime/src/hub_v1/resp_inbound_02_normalized.rs</small> | project_gemini_response<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/gemini/gemini_responses_codec.rs</small> | `v3.protocol_conversion_field_parity` |
| `v3-protocol-field-parity-attempt-inverse-01` | `V3HubRespInbound02Normalized` → `V3HubRespChatProcess03Governed` | anchored | run_json_response_hooks<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_relay_json_hooks.rs</small> | restore_gemini_tool_kinds<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/gemini/gemini_responses_codec.rs</small> | `v3.protocol_conversion_field_parity` |

## v3.protocol_conversion_field_parity

Field-parity contract overlay over existing V3 Relay chains. Source wire is decoded to Chat canonical plus registered payload extensions before Chat Process; outbound projection consumes only governed Chat semantics. Arguments, client metadata, reasoning effort/budget/summary/context/mode/include/display, and other payload fields stay in the data plane. Routing/switch/retry control stays in typed control resources/MetadataCenter, and neither side reconstructs the other. It does not introduce a separate runtime lifecycle or any server/SSE/provider-transport owner.

Owner feature: `v3.protocol_conversion_field_parity`

```mermaid
flowchart TD
  subgraph c_52_v3_protocol_conversion_field_parity_m_provider_compat_core["provider-compat-core"]
    c_52_v3_protocol_conversion_field_parity_5["provider-compat-core<br/>NamespaceToolIdentityRegistry::project_responses_history_references<br/><small>provider-compat-core/src/namespace_identity.rs</small>"]
  end
  subgraph c_52_v3_protocol_conversion_field_parity_m_v3_runtime["v3-runtime"]
    c_52_v3_protocol_conversion_field_parity_2["v3-runtime<br/>responses_openai_chat_field_parity_request_matrix<br/><small>routecodex-v3-runtime/tests/responses_relay_field_parity_integration.rs</small>"]
    c_52_v3_protocol_conversion_field_parity_10["v3-runtime<br/>responses_openai_chat_field_parity_response_matrix<br/><small>routecodex-v3-runtime/tests/responses_relay_field_parity_integration.rs</small>"]
    c_52_v3_protocol_conversion_field_parity_12["v3-runtime<br/>responses_relay_reasoning_effort_projects_minimax_adaptive_thinking<br/><small>routecodex-v3-runtime/tests/responses_relay_anthropic_provider_wire_integration.rs</small>"]
    c_52_v3_protocol_conversion_field_parity_14["v3-runtime<br/>anthropic_responses_field_parity_request_matrix<br/><small>routecodex-v3-runtime/tests/anthropic_relay_runtime_integration.rs</small>"]
    c_52_v3_protocol_conversion_field_parity_16["v3-runtime<br/>anthropic_responses_field_parity_response_matrix<br/><small>routecodex-v3-runtime/tests/anthropic_relay_runtime_integration.rs</small>"]
    c_52_v3_protocol_conversion_field_parity_18["v3-runtime<br/>openai_chat_same_protocol_field_parity_request_response_matrix<br/><small>routecodex-v3-runtime/tests/openai_chat_relay_runtime_integration.rs</small>"]
  end
  subgraph c_52_v3_protocol_conversion_field_parity_m_v3_runtime__hub_v1["v3-runtime::hub_v1"]
    c_52_v3_protocol_conversion_field_parity_0["v3-runtime::hub_v1<br/>build_v3_hub_req_inbound_02_result_from_v3_hub_req_inbound_01<br/><small>routecodex-v3-runtime/src/hub_v1/req_inbound_02_normalized.rs</small>"]
    c_52_v3_protocol_conversion_field_parity_1["v3-runtime::hub_v1<br/>build_v3_chat_canonical_request_from_responses_payload_for_req_inbound_compat<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_openai_codec.rs</small>"]
    c_52_v3_protocol_conversion_field_parity_3["v3-runtime::hub_v1<br/>build_v3_openai_chat_standard_request_from_chat_canonical<br/><small>routecodex-v3-runtime/src/hub_v1/operators/outbound_format/request_outbound_format.rs</small>"]
    c_52_v3_protocol_conversion_field_parity_4["v3-runtime::hub_v1<br/>project_v3_operation_runner_standard_provider_request<br/><small>routecodex-v3-runtime/src/hub_v1/req_outbound_07_provider_semantic.rs</small>"]
    c_52_v3_protocol_conversion_field_parity_6["v3-runtime::hub_v1<br/>build_v3_openai_chat_assistant_tool_call_message<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_openai_codec.rs</small>"]
    c_52_v3_protocol_conversion_field_parity_7["v3-runtime::hub_v1<br/>project_v3_responses_tool_call_to_openai_chat<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_openai_codec.rs</small>"]
    c_52_v3_protocol_conversion_field_parity_8["v3-runtime::hub_v1<br/>run_json_response_hooks<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_relay_json_hooks.rs</small>"]
    c_52_v3_protocol_conversion_field_parity_9["v3-runtime::hub_v1<br/>project_v3_responses_client_completed_response<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_relay_runtime.rs</small>"]
    c_52_v3_protocol_conversion_field_parity_11["v3-runtime::hub_v1<br/>build_v3_responses_provider_response_from_openai_chat_payload<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_openai_chat_conversion.rs</small>"]
    c_52_v3_protocol_conversion_field_parity_13["v3-runtime::hub_v1<br/>build_provider_req_compat_06_from_v3_hub_req_outbound_07<br/><small>routecodex-v3-runtime/src/hub_v1/provider_req_compat_06_provider_compat.rs</small>"]
    c_52_v3_protocol_conversion_field_parity_15["v3-runtime::hub_v1<br/>encode_v3_anthropic_request_as_responses_semantic<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/anthropic/anthropic_codec.rs</small>"]
    c_52_v3_protocol_conversion_field_parity_17["v3-runtime::hub_v1<br/>project_v3_responses_json_as_anthropic_message<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/anthropic/anthropic_relay_runtime_codec.rs</small>"]
    c_52_v3_protocol_conversion_field_parity_19["v3-runtime::hub_v1<br/>execute_v3_openai_chat_relay_runtime<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/openai_chat/openai_chat_relay_runtime.rs</small>"]
  end
  c_52_v3_protocol_conversion_field_parity_0 -->|v3-protocol-field-parity-responses-chat-inbound-order-01<br/>V3HubReqInbound01ClientRaw → V3HubReqInbound02Normalized| c_52_v3_protocol_conversion_field_parity_1
  c_52_v3_protocol_conversion_field_parity_2 -->|v3-protocol-field-parity-responses-chat-req-01<br/>V3HubReqOutbound07ProviderSemantic → V3ProviderReqOutbound08WirePayload| c_52_v3_protocol_conversion_field_parity_3
  c_52_v3_protocol_conversion_field_parity_4 -->|v3-protocol-field-parity-responses-history-association-01<br/>V3HubReqOutbound07ProviderSemantic → ProviderReqCompat06ProviderCompat| c_52_v3_protocol_conversion_field_parity_5
  c_52_v3_protocol_conversion_field_parity_6 -->|v3-protocol-field-parity-responses-chat-malformed-arguments-project-01<br/>ProviderReqCompat06ProviderCompat → V3ProviderReqOutbound08WirePayload| c_52_v3_protocol_conversion_field_parity_7
  c_52_v3_protocol_conversion_field_parity_8 -->|v3-protocol-field-parity-responses-client-project-01<br/>V3HubRespChatProcess03Governed → V3HubRespOutbound05ClientSemantic| c_52_v3_protocol_conversion_field_parity_9
  c_52_v3_protocol_conversion_field_parity_10 -->|v3-protocol-field-parity-responses-chat-resp-01<br/>V3ProviderRespInbound01Raw → V3HubRespInbound02Normalized| c_52_v3_protocol_conversion_field_parity_11
  c_52_v3_protocol_conversion_field_parity_12 -->|v3-protocol-field-parity-responses-anthropic-req-01<br/>V3HubReqOutbound07ProviderSemantic → ProviderReqCompat06ProviderCompat| c_52_v3_protocol_conversion_field_parity_13
  c_52_v3_protocol_conversion_field_parity_14 -->|v3-protocol-field-parity-anthropic-responses-req-01<br/>V3HubReqInbound02Normalized → V3HubReqOutbound07ProviderSemantic| c_52_v3_protocol_conversion_field_parity_15
  c_52_v3_protocol_conversion_field_parity_16 -->|v3-protocol-field-parity-responses-anthropic-resp-01<br/>V3HubRespOutbound05ClientSemantic → V3ServerRespOutbound06ClientFrame| c_52_v3_protocol_conversion_field_parity_17
  c_52_v3_protocol_conversion_field_parity_18 -->|v3-protocol-field-parity-openai-chat-same-protocol-01<br/>V3OpenAiChatRelayRuntimeInput → V3ServerRespOutbound06ClientFrame| c_52_v3_protocol_conversion_field_parity_19
```

| Step | Node edge | Status | Caller | Callee | Owner |
| --- | --- | --- | --- | --- | --- |
| `v3-protocol-field-parity-responses-chat-inbound-order-01` | `V3HubReqInbound01ClientRaw` → `V3HubReqInbound02Normalized` | anchored | build_v3_hub_req_inbound_02_result_from_v3_hub_req_inbound_01<br/><small>routecodex-v3-runtime/src/hub_v1/req_inbound_02_normalized.rs</small> | build_v3_chat_canonical_request_from_responses_payload_for_req_inbound_compat<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_openai_codec.rs</small> | `v3.protocol_conversion_field_parity` |
| `v3-protocol-field-parity-responses-chat-req-01` | `V3HubReqOutbound07ProviderSemantic` → `V3ProviderReqOutbound08WirePayload` | anchored | responses_openai_chat_field_parity_request_matrix<br/><small>routecodex-v3-runtime/tests/responses_relay_field_parity_integration.rs</small> | build_v3_openai_chat_standard_request_from_chat_canonical<br/><small>routecodex-v3-runtime/src/hub_v1/operators/outbound_format/request_outbound_format.rs</small> | `v3.protocol_conversion_field_parity` |
| `v3-protocol-field-parity-responses-history-association-01` | `V3HubReqOutbound07ProviderSemantic` → `ProviderReqCompat06ProviderCompat` | anchored | project_v3_operation_runner_standard_provider_request<br/><small>routecodex-v3-runtime/src/hub_v1/req_outbound_07_provider_semantic.rs</small> | NamespaceToolIdentityRegistry::project_responses_history_references<br/><small>provider-compat-core/src/namespace_identity.rs</small> | `v3.protocol_conversion_field_parity` |
| `v3-protocol-field-parity-responses-chat-malformed-arguments-project-01` | `ProviderReqCompat06ProviderCompat` → `V3ProviderReqOutbound08WirePayload` | anchored | build_v3_openai_chat_assistant_tool_call_message<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_openai_codec.rs</small> | project_v3_responses_tool_call_to_openai_chat<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_openai_codec.rs</small> | `v3.protocol_conversion_field_parity` |
| `v3-protocol-field-parity-responses-client-project-01` | `V3HubRespChatProcess03Governed` → `V3HubRespOutbound05ClientSemantic` | anchored | run_json_response_hooks<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_relay_json_hooks.rs</small> | project_v3_responses_client_completed_response<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_relay_runtime.rs</small> | `v3.protocol_conversion_field_parity` |
| `v3-protocol-field-parity-responses-chat-resp-01` | `V3ProviderRespInbound01Raw` → `V3HubRespInbound02Normalized` | anchored | responses_openai_chat_field_parity_response_matrix<br/><small>routecodex-v3-runtime/tests/responses_relay_field_parity_integration.rs</small> | build_v3_responses_provider_response_from_openai_chat_payload<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_openai_chat_conversion.rs</small> | `v3.protocol_conversion_field_parity` |
| `v3-protocol-field-parity-responses-anthropic-req-01` | `V3HubReqOutbound07ProviderSemantic` → `ProviderReqCompat06ProviderCompat` | anchored | responses_relay_reasoning_effort_projects_minimax_adaptive_thinking<br/><small>routecodex-v3-runtime/tests/responses_relay_anthropic_provider_wire_integration.rs</small> | build_provider_req_compat_06_from_v3_hub_req_outbound_07<br/><small>routecodex-v3-runtime/src/hub_v1/provider_req_compat_06_provider_compat.rs</small> | `v3.protocol_conversion_field_parity` |
| `v3-protocol-field-parity-anthropic-responses-req-01` | `V3HubReqInbound02Normalized` → `V3HubReqOutbound07ProviderSemantic` | anchored | anthropic_responses_field_parity_request_matrix<br/><small>routecodex-v3-runtime/tests/anthropic_relay_runtime_integration.rs</small> | encode_v3_anthropic_request_as_responses_semantic<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/anthropic/anthropic_codec.rs</small> | `v3.protocol_conversion_field_parity` |
| `v3-protocol-field-parity-responses-anthropic-resp-01` | `V3HubRespOutbound05ClientSemantic` → `V3ServerRespOutbound06ClientFrame` | anchored | anthropic_responses_field_parity_response_matrix<br/><small>routecodex-v3-runtime/tests/anthropic_relay_runtime_integration.rs</small> | project_v3_responses_json_as_anthropic_message<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/anthropic/anthropic_relay_runtime_codec.rs</small> | `v3.protocol_conversion_field_parity` |
| `v3-protocol-field-parity-openai-chat-same-protocol-01` | `V3OpenAiChatRelayRuntimeInput` → `V3ServerRespOutbound06ClientFrame` | anchored | openai_chat_same_protocol_field_parity_request_response_matrix<br/><small>routecodex-v3-runtime/tests/openai_chat_relay_runtime_integration.rs</small> | execute_v3_openai_chat_relay_runtime<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/openai_chat/openai_chat_relay_runtime.rs</small> | `v3.protocol_conversion_field_parity` |

## v3.responses_relay.source_server_entry

Source-only explicit Responses /v1/responses Relay binding: controlled manifests may bind Relay, while V2/default projection remains Direct; Server dispatch enters the declared Relay runtime only for that explicit binding, and controlled JSON/SSE/dry-run tests prove one fixed Hub Relay lifecycle without default cutover.

Owner feature: `v3.hub_relay_runtime_closeout`

```mermaid
flowchart TD
  subgraph c_53_v3_responses_relay_source_server_entry_m_v3_provider_responses["v3-provider-responses"]
    c_53_v3_responses_relay_source_server_entry_6["v3-provider-responses<br/>V3Transport13ResponsesRequest::provider_request_projection<br/><small>routecodex-v3-provider-responses/src/transport.rs</small>"]
  end
  subgraph c_53_v3_responses_relay_source_server_entry_m_v3_runtime__hub_v1["v3-runtime::hub_v1"]
    c_53_v3_responses_relay_source_server_entry_1["v3-runtime::hub_v1<br/>execute_v3_responses_relay_runtime_with_default_transport_health<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_relay_runtime.rs</small>"]
    c_53_v3_responses_relay_source_server_entry_5["v3-runtime::hub_v1<br/>execute_v3_responses_relay_dry_run_runtime<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_relay_dry_run.rs</small>"]
  end
  subgraph c_53_v3_responses_relay_source_server_entry_m_v3_server["v3-server"]
    c_53_v3_responses_relay_source_server_entry_0["v3-server<br/>responses_relay_manifest<br/><small>routecodex-v3-server/tests/multi_listener_server.rs</small>"]
    c_53_v3_responses_relay_source_server_entry_2["v3-server<br/>pending_endpoint<br/><small>routecodex-v3-server/src/endpoint_handlers.rs</small>"]
    c_53_v3_responses_relay_source_server_entry_3["v3-server<br/>finalize_v3_responses_relay_server_output<br/><small>routecodex-v3-server/src/live_snapshot.rs</small>"]
    c_53_v3_responses_relay_source_server_entry_4["v3-server<br/>responses_relay_output_response<br/><small>routecodex-v3-server/src/executors.rs</small>"]
  end
  c_53_v3_responses_relay_source_server_entry_0 -->|v3-responses-relay-server-01<br/>V3Config05ManifestPublished → V3EntryBind04ExecutionBindingProjected| c_53_v3_responses_relay_source_server_entry_1
  c_53_v3_responses_relay_source_server_entry_2 -->|v3-responses-relay-server-02<br/>V3EntryBind04ExecutionBindingProjected → V3HubReqInbound01ClientRaw| c_53_v3_responses_relay_source_server_entry_1
  c_53_v3_responses_relay_source_server_entry_3 -->|v3-responses-relay-server-03<br/>V3HubReqInbound01ClientRaw → V3ServerRespOutbound06ClientFrame| c_53_v3_responses_relay_source_server_entry_4
  c_53_v3_responses_relay_source_server_entry_5 -->|v3-responses-relay-server-04<br/>V3ProviderReqOutbound09TransportRequest → V3DryRunNoNetworkTerminalEffect| c_53_v3_responses_relay_source_server_entry_6
```

| Step | Node edge | Status | Caller | Callee | Owner |
| --- | --- | --- | --- | --- | --- |
| `v3-responses-relay-server-01` | `V3Config05ManifestPublished` → `V3EntryBind04ExecutionBindingProjected` | anchored | responses_relay_manifest<br/><small>routecodex-v3-server/tests/multi_listener_server.rs</small> | execute_v3_responses_relay_runtime_with_default_transport_health<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_relay_runtime.rs</small> | `v3.hub_relay_runtime_closeout` |
| `v3-responses-relay-server-02` | `V3EntryBind04ExecutionBindingProjected` → `V3HubReqInbound01ClientRaw` | anchored | pending_endpoint<br/><small>routecodex-v3-server/src/endpoint_handlers.rs</small> | execute_v3_responses_relay_runtime_with_default_transport_health<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_relay_runtime.rs</small> | `v3.hub_relay_runtime_closeout` |
| `v3-responses-relay-server-03` | `V3HubReqInbound01ClientRaw` → `V3ServerRespOutbound06ClientFrame` | anchored | finalize_v3_responses_relay_server_output<br/><small>routecodex-v3-server/src/live_snapshot.rs</small> | responses_relay_output_response<br/><small>routecodex-v3-server/src/executors.rs</small> | `v3.hub_relay_runtime_closeout` |
| `v3-responses-relay-server-04` | `V3ProviderReqOutbound09TransportRequest` → `V3DryRunNoNetworkTerminalEffect` | anchored | execute_v3_responses_relay_dry_run_runtime<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_relay_dry_run.rs</small> | V3Transport13ResponsesRequest::provider_request_projection<br/><small>routecodex-v3-provider-responses/src/transport.rs</small> | `v3.hub_relay_runtime_closeout` |

## v3.error.raw_wire_evidence

Responses terminal failures and Chat failed attempts enqueue private diagnostic evidence through the Server-owned side channel. Runtime observations retain failure-only admitted request/response evidence before candidate switching; Server serializes it with original typed sources even when a later Provider succeeds. Diagnostic writes do not alter provider selection or client framing.

Owner feature: `v3.error.raw_wire_evidence`

```mermaid
flowchart TD
  subgraph c_54_v3_error_raw_wire_evidence_m_v3_debug["v3-debug"]
    c_54_v3_error_raw_wire_evidence_6["v3-debug<br/>run_v3_codex_sample_persist_worker<br/><small>routecodex-v3-debug/src/sample_store.rs</small>"]
    c_54_v3_error_raw_wire_evidence_7["v3-debug<br/>persist_v3_codex_sample_persist_job<br/><small>routecodex-v3-debug/src/sample_store.rs</small>"]
    c_54_v3_error_raw_wire_evidence_8["v3-debug<br/>record_v3_codex_sample_persist_failure<br/><small>routecodex-v3-debug/src/sample_store.rs</small>"]
  end
  subgraph c_54_v3_error_raw_wire_evidence_m_v3_runtime["v3-runtime"]
    c_54_v3_error_raw_wire_evidence_2["v3-runtime<br/>execute_v3_responses_direct_runtime_kernel_core<br/><small>routecodex-v3-runtime/src/kernel.rs</small>"]
  end
  subgraph c_54_v3_error_raw_wire_evidence_m_v3_runtime__hub_v1["v3-runtime::hub_v1"]
    c_54_v3_error_raw_wire_evidence_3["v3-runtime::hub_v1<br/>build_v3_runtime_provider_failed_attempt_evidence_from_error<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_runtime_shared.rs</small>"]
  end
  subgraph c_54_v3_error_raw_wire_evidence_m_v3_server["v3-server"]
    c_54_v3_error_raw_wire_evidence_0["v3-server<br/>finalize_v3_responses_relay_server_output<br/><small>routecodex-v3-server/src/live_snapshot.rs</small>"]
    c_54_v3_error_raw_wire_evidence_1["v3-server<br/>persist_v3_error_evidence_payload<br/><small>routecodex-v3-server/src/live_snapshot.rs</small>"]
    c_54_v3_error_raw_wire_evidence_4["v3-server<br/>publish_v3_responses_closeout_observations<br/><small>routecodex-v3-server/src/live_snapshot_projections.rs</small>"]
    c_54_v3_error_raw_wire_evidence_5["v3-server<br/>persist_v3_chat_failure_evidence_sources<br/><small>routecodex-v3-server/src/live_snapshot_projections.rs</small>"]
    c_54_v3_error_raw_wire_evidence_9["v3-server<br/>execute_v3_non_responses_protocol_branch<br/><small>routecodex-v3-server/src/endpoint_handlers.rs</small>"]
    c_54_v3_error_raw_wire_evidence_10["v3-server<br/>persist_v3_chat_failure_evidence<br/><small>routecodex-v3-server/src/lib.rs</small>"]
    c_54_v3_error_raw_wire_evidence_11["v3-server<br/>execute_v3_openai_chat_direct_server_outcome<br/><small>routecodex-v3-server/src/executors.rs</small>"]
  end
  c_54_v3_error_raw_wire_evidence_0 -->|v3-responses-relay-error-evidence-01<br/>V3Error06ClientProjected → V3ErrorEvidencePersistQueued| c_54_v3_error_raw_wire_evidence_1
  c_54_v3_error_raw_wire_evidence_2 -->|v3-responses-direct-error-evidence-01<br/>V3ProviderError → V3RuntimeProviderFailureObservation| c_54_v3_error_raw_wire_evidence_3
  c_54_v3_error_raw_wire_evidence_4 -->|v3-responses-direct-error-evidence-02<br/>V3RuntimeProviderFailureObservation → V3ChatFailedAttemptEvidenceSerialized| c_54_v3_error_raw_wire_evidence_5
  c_54_v3_error_raw_wire_evidence_6 -->|v3-responses-relay-error-evidence-02<br/>V3ErrorEvidencePersistQueued → V3ErrorEvidenceFlushOnTerminalFailure| c_54_v3_error_raw_wire_evidence_7
  c_54_v3_error_raw_wire_evidence_7 -->|v3-responses-relay-error-evidence-03<br/>V3ErrorEvidencePersistFailed → V3ErrorEvidencePersistFailureReported| c_54_v3_error_raw_wire_evidence_8
  c_54_v3_error_raw_wire_evidence_9 -->|v3-chat-relay-error-evidence-01<br/>V3OpenAiChatRelayRuntimeOutput → V3ChatFailedAttemptEvidence| c_54_v3_error_raw_wire_evidence_10
  c_54_v3_error_raw_wire_evidence_10 -->|v3-chat-relay-error-evidence-02<br/>V3ChatFailedAttemptEvidence → V3ChatFailedAttemptEvidenceSerialized| c_54_v3_error_raw_wire_evidence_5
  c_54_v3_error_raw_wire_evidence_5 -->|v3-chat-relay-error-evidence-03<br/>V3ChatFailedAttemptEvidenceSerialized → V3ErrorEvidencePersistQueued| c_54_v3_error_raw_wire_evidence_1
  c_54_v3_error_raw_wire_evidence_11 -->|v3-chat-direct-error-evidence-01<br/>V3ResponsesDirectRuntimeOutput → V3ChatFailedAttemptEvidenceSerialized| c_54_v3_error_raw_wire_evidence_5
  c_54_v3_error_raw_wire_evidence_11 -->|v3-chat-direct-relay-error-evidence-01<br/>V3OpenAiChatRelayRuntimeOutput → V3ChatFailedAttemptEvidence| c_54_v3_error_raw_wire_evidence_10
  c_54_v3_error_raw_wire_evidence_11 -->|v3-chat-direct-compaction-error-evidence-01<br/>V3ResponsesProtocolRelayHandoff → V3ChatFailedAttemptEvidenceSerialized| c_54_v3_error_raw_wire_evidence_5
```

| Step | Node edge | Status | Caller | Callee | Owner |
| --- | --- | --- | --- | --- | --- |
| `v3-responses-relay-error-evidence-01` | `V3Error06ClientProjected` → `V3ErrorEvidencePersistQueued` | anchored | finalize_v3_responses_relay_server_output<br/><small>routecodex-v3-server/src/live_snapshot.rs</small> | persist_v3_error_evidence_payload<br/><small>routecodex-v3-server/src/live_snapshot.rs</small> | `v3.error.raw_wire_evidence` |
| `v3-responses-direct-error-evidence-01` | `V3ProviderError` → `V3RuntimeProviderFailureObservation` | anchored | execute_v3_responses_direct_runtime_kernel_core<br/><small>routecodex-v3-runtime/src/kernel.rs</small> | build_v3_runtime_provider_failed_attempt_evidence_from_error<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_runtime_shared.rs</small> | `v3.responses_direct_mvp_architecture` |
| `v3-responses-direct-error-evidence-02` | `V3RuntimeProviderFailureObservation` → `V3ChatFailedAttemptEvidenceSerialized` | anchored | publish_v3_responses_closeout_observations<br/><small>routecodex-v3-server/src/live_snapshot_projections.rs</small> | persist_v3_chat_failure_evidence_sources<br/><small>routecodex-v3-server/src/live_snapshot_projections.rs</small> | `v3.error.raw_wire_evidence` |
| `v3-responses-relay-error-evidence-02` | `V3ErrorEvidencePersistQueued` → `V3ErrorEvidenceFlushOnTerminalFailure` | anchored | run_v3_codex_sample_persist_worker<br/><small>routecodex-v3-debug/src/sample_store.rs</small> | persist_v3_codex_sample_persist_job<br/><small>routecodex-v3-debug/src/sample_store.rs</small> | `v3.error.raw_wire_evidence` |
| `v3-responses-relay-error-evidence-03` | `V3ErrorEvidencePersistFailed` → `V3ErrorEvidencePersistFailureReported` | anchored | persist_v3_codex_sample_persist_job<br/><small>routecodex-v3-debug/src/sample_store.rs</small> | record_v3_codex_sample_persist_failure<br/><small>routecodex-v3-debug/src/sample_store.rs</small> | `v3.error.raw_wire_evidence` |
| `v3-chat-relay-error-evidence-01` | `V3OpenAiChatRelayRuntimeOutput` → `V3ChatFailedAttemptEvidence` | anchored | execute_v3_non_responses_protocol_branch<br/><small>routecodex-v3-server/src/endpoint_handlers.rs</small> | persist_v3_chat_failure_evidence<br/><small>routecodex-v3-server/src/lib.rs</small> | `v3.error.raw_wire_evidence` |
| `v3-chat-relay-error-evidence-02` | `V3ChatFailedAttemptEvidence` → `V3ChatFailedAttemptEvidenceSerialized` | anchored | persist_v3_chat_failure_evidence<br/><small>routecodex-v3-server/src/lib.rs</small> | persist_v3_chat_failure_evidence_sources<br/><small>routecodex-v3-server/src/live_snapshot_projections.rs</small> | `v3.error.raw_wire_evidence` |
| `v3-chat-relay-error-evidence-03` | `V3ChatFailedAttemptEvidenceSerialized` → `V3ErrorEvidencePersistQueued` | anchored | persist_v3_chat_failure_evidence_sources<br/><small>routecodex-v3-server/src/live_snapshot_projections.rs</small> | persist_v3_error_evidence_payload<br/><small>routecodex-v3-server/src/live_snapshot.rs</small> | `v3.error.raw_wire_evidence` |
| `v3-chat-direct-error-evidence-01` | `V3ResponsesDirectRuntimeOutput` → `V3ChatFailedAttemptEvidenceSerialized` | anchored | execute_v3_openai_chat_direct_server_outcome<br/><small>routecodex-v3-server/src/executors.rs</small> | persist_v3_chat_failure_evidence_sources<br/><small>routecodex-v3-server/src/live_snapshot_projections.rs</small> | `v3.error.raw_wire_evidence` |
| `v3-chat-direct-relay-error-evidence-01` | `V3OpenAiChatRelayRuntimeOutput` → `V3ChatFailedAttemptEvidence` | anchored | execute_v3_openai_chat_direct_server_outcome<br/><small>routecodex-v3-server/src/executors.rs</small> | persist_v3_chat_failure_evidence<br/><small>routecodex-v3-server/src/lib.rs</small> | `v3.error.raw_wire_evidence` |
| `v3-chat-direct-compaction-error-evidence-01` | `V3ResponsesProtocolRelayHandoff` → `V3ChatFailedAttemptEvidenceSerialized` | anchored | execute_v3_openai_chat_direct_server_outcome<br/><small>routecodex-v3-server/src/executors.rs</small> | persist_v3_chat_failure_evidence_sources<br/><small>routecodex-v3-server/src/live_snapshot_projections.rs</small> | `v3.error.raw_wire_evidence` |

## v3.resp03_tool_governance_gap_closeout

Resp03 response small skeleton: provider-neutral text harvest occurs before finish_reason branch; tool_call branch runs ordinary tool governance; terminal branch preserves response semantics (a completed tool-call response stays completed/tool_calls, never a fabricated requires_action); Resp05 consumes the governed response directly.

Owner feature: `v3.resp03_tool_governance_gap_closeout`
Manifest: `docs/architecture/manifests/v3.resp03_tool_governance_gap_closeout.mainline.yml`

```mermaid
flowchart TD
  subgraph c_55_v3_resp03_tool_governance_gap_closeout_m_v3_runtime__hub_v1["v3-runtime::hub_v1"]
    c_55_v3_resp03_tool_governance_gap_closeout_0["v3-runtime::hub_v1<br/>govern_v3_hub_relay_response<br/><small>routecodex-v3-runtime/src/hub_v1/resp_chat_process_03_governed.rs</small>"]
    c_55_v3_resp03_tool_governance_gap_closeout_1["v3-runtime::hub_v1<br/>strip_v3_resp03_encrypted_reasoning_content<br/><small>routecodex-v3-runtime/src/hub_v1/resp_chat_process_03_governed.rs</small>"]
    c_55_v3_resp03_tool_governance_gap_closeout_2["v3-runtime::hub_v1<br/>inspect_v3_resp03_finish_reason<br/><small>routecodex-v3-runtime/src/hub_v1/resp_chat_process_03_governed.rs</small>"]
    c_55_v3_resp03_tool_governance_gap_closeout_3["v3-runtime::hub_v1<br/>project_v3_apply_patch_freeform_calls_at_resp03<br/><small>routecodex-v3-runtime/src/hub_v1/resp_chat_process_03_governed.rs</small>"]
    c_55_v3_resp03_tool_governance_gap_closeout_4["v3-runtime::hub_v1<br/>run_v3_relay_response_json_graph<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_runtime_core.rs</small>"]
    c_55_v3_resp03_tool_governance_gap_closeout_5["v3-runtime::hub_v1<br/>InverseProjectClientResponseOperator::new<br/><small>routecodex-v3-runtime/src/hub_v1/resp_outbound_05_client_semantic.rs</small>"]
    c_55_v3_resp03_tool_governance_gap_closeout_6["v3-runtime::hub_v1<br/>FrameCommittedClientResponseJsonOperator::new<br/><small>routecodex-v3-runtime/src/hub_v1/server_resp_outbound_06_client_frame.rs</small>"]
  end
  c_55_v3_resp03_tool_governance_gap_closeout_0 -->|v3-resp03-tool-governance-01<br/>V3HubRespInbound02Normalized → V3HubRespChatProcess03Governed| c_55_v3_resp03_tool_governance_gap_closeout_1
  c_55_v3_resp03_tool_governance_gap_closeout_0 -->|v3-resp03-tool-governance-02<br/>V3HubRespChatProcess03Governed → V3Resp03FinishReasonBranch| c_55_v3_resp03_tool_governance_gap_closeout_2
  c_55_v3_resp03_tool_governance_gap_closeout_0 -->|v3-resp03-tool-governance-04<br/>V3Resp03FinishReasonBranch → V3Resp03OrdinaryToolGovernance| c_55_v3_resp03_tool_governance_gap_closeout_3
  c_55_v3_resp03_tool_governance_gap_closeout_4 -->|v3-resp03-tool-governance-05<br/>V3Resp03OrdinaryToolGovernance → V3HubRespOutbound05ClientSemantic| c_55_v3_resp03_tool_governance_gap_closeout_5
  c_55_v3_resp03_tool_governance_gap_closeout_4 -->|v3-resp03-tool-governance-06<br/>V3HubRespOutbound05ClientSemantic → V3ServerRespOutbound06ClientFrame| c_55_v3_resp03_tool_governance_gap_closeout_6
```

| Step | Node edge | Status | Caller | Callee | Owner |
| --- | --- | --- | --- | --- | --- |
| `v3-resp03-tool-governance-01` | `V3HubRespInbound02Normalized` → `V3HubRespChatProcess03Governed` | anchored | govern_v3_hub_relay_response<br/><small>routecodex-v3-runtime/src/hub_v1/resp_chat_process_03_governed.rs</small> | strip_v3_resp03_encrypted_reasoning_content<br/><small>routecodex-v3-runtime/src/hub_v1/resp_chat_process_03_governed.rs</small> | `v3.resp03_tool_governance_gap_closeout` |
| `v3-resp03-tool-governance-02` | `V3HubRespChatProcess03Governed` → `V3Resp03FinishReasonBranch` | anchored | govern_v3_hub_relay_response<br/><small>routecodex-v3-runtime/src/hub_v1/resp_chat_process_03_governed.rs</small> | inspect_v3_resp03_finish_reason<br/><small>routecodex-v3-runtime/src/hub_v1/resp_chat_process_03_governed.rs</small> | `v3.resp03_tool_governance_gap_closeout` |
| `v3-resp03-tool-governance-04` | `V3Resp03FinishReasonBranch` → `V3Resp03OrdinaryToolGovernance` | anchored | govern_v3_hub_relay_response<br/><small>routecodex-v3-runtime/src/hub_v1/resp_chat_process_03_governed.rs</small> | project_v3_apply_patch_freeform_calls_at_resp03<br/><small>routecodex-v3-runtime/src/hub_v1/resp_chat_process_03_governed.rs</small> | `v3.resp03_tool_governance_gap_closeout` |
| `v3-resp03-tool-governance-05` | `V3Resp03OrdinaryToolGovernance` → `V3HubRespOutbound05ClientSemantic` | anchored | run_v3_relay_response_json_graph<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_runtime_core.rs</small> | InverseProjectClientResponseOperator::new<br/><small>routecodex-v3-runtime/src/hub_v1/resp_outbound_05_client_semantic.rs</small> | `v3.resp03_tool_governance_gap_closeout` |
| `v3-resp03-tool-governance-06` | `V3HubRespOutbound05ClientSemantic` → `V3ServerRespOutbound06ClientFrame` | anchored | run_v3_relay_response_json_graph<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_runtime_core.rs</small> | FrameCommittedClientResponseJsonOperator::new<br/><small>routecodex-v3-runtime/src/hub_v1/server_resp_outbound_06_client_frame.rs</small> | `v3.resp03_tool_governance_gap_closeout` |

## v3.live_provider_compat.parity

Docs/verifier lifecycle for V3 live provider compatibility parity; it indexes endpoint/transport/provider evidence and projects production blockers without touching runtime or live config.

Owner feature: `v3.live_provider_compat_parity_closeout`
Manifest: `docs/architecture/manifests/v3.live_provider_compat.parity.yml`

```mermaid
flowchart TD
  subgraph c_56_v3_live_provider_compat_parity_m_docs["docs"]
    c_56_v3_live_provider_compat_parity_2["docs<br/>v3.live_provider_compat.parity<br/><small>docs/architecture/wiki/v3-live-provider-compat-parity.md</small>"]
    c_56_v3_live_provider_compat_parity_3["docs<br/>v3.live_provider_compat_parity_closeout<br/><small>docs/architecture/v3-verification-map.yml</small>"]
  end
  subgraph c_56_v3_live_provider_compat_parity_m_docs__manifest["docs::manifest"]
    c_56_v3_live_provider_compat_parity_1["docs::manifest<br/>lifecycle_id<br/><small>docs/architecture/manifests/v3.live_provider_compat.parity.yml</small>"]
  end
  subgraph c_56_v3_live_provider_compat_parity_m_v3_scripts["v3/scripts"]
    c_56_v3_live_provider_compat_parity_0["v3/scripts<br/>verifierName<br/><small>v3/scripts/architecture/verify-v3-live-provider-compat-parity.mjs</small>"]
  end
  c_56_v3_live_provider_compat_parity_0 -->|v3-live-compat-01<br/>V3LiveCompat01MatrixDeclared → V3LiveCompat02ControlledEvidenceBound| c_56_v3_live_provider_compat_parity_1
  c_56_v3_live_provider_compat_parity_0 -->|v3-live-compat-02<br/>V3LiveCompat02ControlledEvidenceBound → V3LiveCompat03LiveEvidenceBound| c_56_v3_live_provider_compat_parity_2
  c_56_v3_live_provider_compat_parity_0 -->|v3-live-compat-03<br/>V3LiveCompat03LiveEvidenceBound → V3LiveCompat04ProductionReadinessProjected| c_56_v3_live_provider_compat_parity_3
```

| Step | Node edge | Status | Caller | Callee | Owner |
| --- | --- | --- | --- | --- | --- |
| `v3-live-compat-01` | `V3LiveCompat01MatrixDeclared` → `V3LiveCompat02ControlledEvidenceBound` | anchored | verifierName<br/><small>v3/scripts/architecture/verify-v3-live-provider-compat-parity.mjs</small> | lifecycle_id<br/><small>docs/architecture/manifests/v3.live_provider_compat.parity.yml</small> | `v3.live_provider_compat_parity_closeout` |
| `v3-live-compat-02` | `V3LiveCompat02ControlledEvidenceBound` → `V3LiveCompat03LiveEvidenceBound` | anchored | verifierName<br/><small>v3/scripts/architecture/verify-v3-live-provider-compat-parity.mjs</small> | v3.live_provider_compat.parity<br/><small>docs/architecture/wiki/v3-live-provider-compat-parity.md</small> | `v3.live_provider_compat_parity_closeout` |
| `v3-live-compat-03` | `V3LiveCompat03LiveEvidenceBound` → `V3LiveCompat04ProductionReadinessProjected` | anchored | verifierName<br/><small>v3/scripts/architecture/verify-v3-live-provider-compat-parity.mjs</small> | v3.live_provider_compat_parity_closeout<br/><small>docs/architecture/v3-verification-map.yml</small> | `v3.live_provider_compat_parity_closeout` |

## v3.responses.inbound_websocket_proxy

Client-facing Responses WebSocket mode enters RouteCodex through a Server upgrade/framing shell, then dispatches to the configured Responses Direct or Relay Runtime and Provider transport owners.

Owner feature: `v3.responses_inbound_websocket_proxy`
Manifest: `docs/architecture/manifests/v3.responses_inbound_websocket_proxy.mainline.yml`

```mermaid
flowchart TD
  subgraph c_57_v3_responses_inbound_websocket_proxy_m_v3_runtime["v3-runtime"]
    c_57_v3_responses_inbound_websocket_proxy_3["v3-runtime<br/>build_v3_server_03_http_request_raw<br/><small>routecodex-v3-runtime/src/nodes.rs</small>"]
  end
  subgraph c_57_v3_responses_inbound_websocket_proxy_m_v3_server["v3-server"]
    c_57_v3_responses_inbound_websocket_proxy_0["v3-server<br/>responses_websocket_endpoint<br/><small>routecodex-v3-server/src/websocket.rs</small>"]
    c_57_v3_responses_inbound_websocket_proxy_1["v3-server<br/>responses_websocket_session<br/><small>routecodex-v3-server/src/websocket.rs</small>"]
    c_57_v3_responses_inbound_websocket_proxy_2["v3-server<br/>responses_websocket_create_payload<br/><small>routecodex-v3-server/src/websocket.rs</small>"]
    c_57_v3_responses_inbound_websocket_proxy_4["v3-server<br/>handle_responses_websocket_message_with_mode<br/><small>routecodex-v3-server/src/websocket.rs</small>"]
    c_57_v3_responses_inbound_websocket_proxy_5["v3-server<br/>execute_responses_relay_websocket_output<br/><small>routecodex-v3-server/src/websocket.rs</small>"]
    c_57_v3_responses_inbound_websocket_proxy_6["v3-server<br/>send_responses_websocket_frame<br/><small>routecodex-v3-server/src/websocket.rs</small>"]
    c_57_v3_responses_inbound_websocket_proxy_7["v3-server<br/>send_responses_relay_websocket_output<br/><small>routecodex-v3-server/src/websocket.rs</small>"]
  end
  c_57_v3_responses_inbound_websocket_proxy_0 -->|v3-inws-01<br/>V3ResponsesInboundWs01ClientUpgrade → V3ResponsesInboundWs02CreateEventParsed| c_57_v3_responses_inbound_websocket_proxy_1
  c_57_v3_responses_inbound_websocket_proxy_2 -->|v3-inws-02<br/>V3ResponsesInboundWs02CreateEventParsed → V3Server03HttpRequestRaw| c_57_v3_responses_inbound_websocket_proxy_3
  c_57_v3_responses_inbound_websocket_proxy_4 -->|v3-inws-03<br/>V3Server03HttpRequestRaw → V3Resp15ClientPayload| c_57_v3_responses_inbound_websocket_proxy_5
  c_57_v3_responses_inbound_websocket_proxy_6 -->|v3-inws-04<br/>V3Resp15ClientPayload → V3ResponsesInboundWs04ClientEventProjected| c_57_v3_responses_inbound_websocket_proxy_7
```

| Step | Node edge | Status | Caller | Callee | Owner |
| --- | --- | --- | --- | --- | --- |
| `v3-inws-01` | `V3ResponsesInboundWs01ClientUpgrade` → `V3ResponsesInboundWs02CreateEventParsed` | anchored | responses_websocket_endpoint<br/><small>routecodex-v3-server/src/websocket.rs</small> | responses_websocket_session<br/><small>routecodex-v3-server/src/websocket.rs</small> | `v3.responses_inbound_websocket_proxy` |
| `v3-inws-02` | `V3ResponsesInboundWs02CreateEventParsed` → `V3Server03HttpRequestRaw` | anchored | responses_websocket_create_payload<br/><small>routecodex-v3-server/src/websocket.rs</small> | build_v3_server_03_http_request_raw<br/><small>routecodex-v3-runtime/src/nodes.rs</small> | `v3.responses_inbound_websocket_proxy` |
| `v3-inws-03` | `V3Server03HttpRequestRaw` → `V3Resp15ClientPayload` | anchored | handle_responses_websocket_message_with_mode<br/><small>routecodex-v3-server/src/websocket.rs</small> | execute_responses_relay_websocket_output<br/><small>routecodex-v3-server/src/websocket.rs</small> | `v3.responses_inbound_websocket_proxy` |
| `v3-inws-04` | `V3Resp15ClientPayload` → `V3ResponsesInboundWs04ClientEventProjected` | anchored | send_responses_websocket_frame<br/><small>routecodex-v3-server/src/websocket.rs</small> | send_responses_relay_websocket_output<br/><small>routecodex-v3-server/src/websocket.rs</small> | `v3.responses_inbound_websocket_proxy` |

## v3.protocol_normalization_tool_governance_boundary

V3 protocol normalization boundary: protocol codecs perform mapping and shape checks only; Req04 and Resp Chat Process govern nodes own tool identity pairing and uniqueness; Provider compat nodes are skeleton contracts that forbid tool governance and fallback repair.

Owner feature: `v3.protocol_normalization_tool_governance_boundary`
Manifest: `docs/architecture/manifests/v3.protocol_normalization_tool_governance_boundary.mainline.yml`

```mermaid
flowchart TD
  subgraph c_58_v3_protocol_normalization_tool_governance_boundary_m_v3_runtime["v3-runtime"]
    c_58_v3_protocol_normalization_tool_governance_boundary_0["v3-runtime<br/>request_tool_identity_pairing_is_not_normalization<br/><small>routecodex-v3-runtime/tests/hub_openai_chat_codec_characterization.rs</small>"]
    c_58_v3_protocol_normalization_tool_governance_boundary_2["v3-runtime<br/>function_response_identity_pairing_is_not_normalization<br/><small>routecodex-v3-runtime/tests/hub_gemini_codec_characterization.rs</small>"]
    c_58_v3_protocol_normalization_tool_governance_boundary_4["v3-runtime<br/>openai_chat_tool_identity_is_governed_at_req04_after_normalization<br/><small>routecodex-v3-runtime/tests/hub_relay_request_semantics.rs</small>"]
    c_58_v3_protocol_normalization_tool_governance_boundary_6["v3-runtime<br/>gemini_function_response_identity_is_governed_at_req04_after_normalization<br/><small>routecodex-v3-runtime/tests/hub_relay_request_semantics.rs</small>"]
    c_58_v3_protocol_normalization_tool_governance_boundary_7["v3-runtime<br/>response_tool_identity_pairing_is_not_inbound_normalization<br/><small>routecodex-v3-runtime/tests/hub_openai_chat_codec_characterization.rs</small>"]
    c_58_v3_protocol_normalization_tool_governance_boundary_9["v3-runtime<br/>duplicate_response_tool_identity_preserves_function_and_custom_calls<br/><small>routecodex-v3-runtime/tests/hub_relay_response_semantics.rs</small>"]
  end
  subgraph c_58_v3_protocol_normalization_tool_governance_boundary_m_v3_runtime__hub_v1["v3-runtime::hub_v1"]
    c_58_v3_protocol_normalization_tool_governance_boundary_1["v3-runtime::hub_v1<br/>characterize_v3_openai_chat_client_input_to_hub_semantic<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/openai_chat/openai_chat_codec.rs</small>"]
    c_58_v3_protocol_normalization_tool_governance_boundary_3["v3-runtime::hub_v1<br/>characterize_v3_gemini_client_input_to_hub_semantic<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/gemini/gemini_codec.rs</small>"]
    c_58_v3_protocol_normalization_tool_governance_boundary_5["v3-runtime::hub_v1<br/>govern_protocol_tool_identity_at_req04<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_request.rs</small>"]
    c_58_v3_protocol_normalization_tool_governance_boundary_8["v3-runtime::hub_v1<br/>characterize_v3_openai_chat_provider_raw_to_hub_response_semantic<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/openai_chat/openai_chat_codec.rs</small>"]
    c_58_v3_protocol_normalization_tool_governance_boundary_10["v3-runtime::hub_v1<br/>govern_v3_hub_relay_response<br/><small>routecodex-v3-runtime/src/hub_v1/resp_chat_process_03_governed.rs</small>"]
    c_58_v3_protocol_normalization_tool_governance_boundary_11["v3-runtime::hub_v1<br/>all_adjacent_builders_form_the_fixed_typed_topology<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/tests.rs</small>"]
    c_58_v3_protocol_normalization_tool_governance_boundary_12["v3-runtime::hub_v1<br/>build_provider_req_compat_06_from_v3_hub_req_outbound_07<br/><small>routecodex-v3-runtime/src/hub_v1/provider_req_compat_06_provider_compat.rs</small>"]
    c_58_v3_protocol_normalization_tool_governance_boundary_13["v3-runtime::hub_v1<br/>build_provider_resp_compat_02_from_v3_provider_resp_inbound_01<br/><small>routecodex-v3-runtime/src/hub_v1/provider_resp_compat_02_provider_compat.rs</small>"]
  end
  c_58_v3_protocol_normalization_tool_governance_boundary_0 -->|v3-protocol-boundary-req-01<br/>V3OpenAiChatClientInput01Raw → V3OpenAiChatHubRequest02Semantic| c_58_v3_protocol_normalization_tool_governance_boundary_1
  c_58_v3_protocol_normalization_tool_governance_boundary_2 -->|v3-protocol-boundary-req-02<br/>V3GeminiClientInput01Raw → V3GeminiHubRequest02Semantic| c_58_v3_protocol_normalization_tool_governance_boundary_3
  c_58_v3_protocol_normalization_tool_governance_boundary_4 -->|v3-protocol-boundary-req-03<br/>V3HubReqInbound02Normalized → V3HubReqChatProcess04Governed| c_58_v3_protocol_normalization_tool_governance_boundary_5
  c_58_v3_protocol_normalization_tool_governance_boundary_6 -->|v3-protocol-boundary-req-04<br/>V3HubReqInbound02Normalized → V3HubReqChatProcess04Governed| c_58_v3_protocol_normalization_tool_governance_boundary_5
  c_58_v3_protocol_normalization_tool_governance_boundary_7 -->|v3-protocol-boundary-resp-01<br/>V3OpenAiChatProviderRaw04Response → V3OpenAiChatHubResponse05Semantic| c_58_v3_protocol_normalization_tool_governance_boundary_8
  c_58_v3_protocol_normalization_tool_governance_boundary_9 -->|v3-protocol-boundary-resp-02<br/>V3HubRespInbound02Normalized → V3HubRespChatProcess03Governed| c_58_v3_protocol_normalization_tool_governance_boundary_10
  c_58_v3_protocol_normalization_tool_governance_boundary_11 -->|v3-protocol-boundary-compat-01<br/>HubReqOutbound05ProviderSemantic → ProviderReqCompat06ProviderCompat| c_58_v3_protocol_normalization_tool_governance_boundary_12
  c_58_v3_protocol_normalization_tool_governance_boundary_11 -->|v3-protocol-boundary-compat-02<br/>ProviderRespInbound01Raw → ProviderRespCompat02ProviderCompat| c_58_v3_protocol_normalization_tool_governance_boundary_13
```

| Step | Node edge | Status | Caller | Callee | Owner |
| --- | --- | --- | --- | --- | --- |
| `v3-protocol-boundary-req-01` | `V3OpenAiChatClientInput01Raw` → `V3OpenAiChatHubRequest02Semantic` | anchored | request_tool_identity_pairing_is_not_normalization<br/><small>routecodex-v3-runtime/tests/hub_openai_chat_codec_characterization.rs</small> | characterize_v3_openai_chat_client_input_to_hub_semantic<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/openai_chat/openai_chat_codec.rs</small> | `v3.protocol_normalization_tool_governance_boundary` |
| `v3-protocol-boundary-req-02` | `V3GeminiClientInput01Raw` → `V3GeminiHubRequest02Semantic` | anchored | function_response_identity_pairing_is_not_normalization<br/><small>routecodex-v3-runtime/tests/hub_gemini_codec_characterization.rs</small> | characterize_v3_gemini_client_input_to_hub_semantic<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/gemini/gemini_codec.rs</small> | `v3.protocol_normalization_tool_governance_boundary` |
| `v3-protocol-boundary-req-03` | `V3HubReqInbound02Normalized` → `V3HubReqChatProcess04Governed` | anchored | openai_chat_tool_identity_is_governed_at_req04_after_normalization<br/><small>routecodex-v3-runtime/tests/hub_relay_request_semantics.rs</small> | govern_protocol_tool_identity_at_req04<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_request.rs</small> | `v3.protocol_normalization_tool_governance_boundary` |
| `v3-protocol-boundary-req-04` | `V3HubReqInbound02Normalized` → `V3HubReqChatProcess04Governed` | anchored | gemini_function_response_identity_is_governed_at_req04_after_normalization<br/><small>routecodex-v3-runtime/tests/hub_relay_request_semantics.rs</small> | govern_protocol_tool_identity_at_req04<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_request.rs</small> | `v3.protocol_normalization_tool_governance_boundary` |
| `v3-protocol-boundary-resp-01` | `V3OpenAiChatProviderRaw04Response` → `V3OpenAiChatHubResponse05Semantic` | anchored | response_tool_identity_pairing_is_not_inbound_normalization<br/><small>routecodex-v3-runtime/tests/hub_openai_chat_codec_characterization.rs</small> | characterize_v3_openai_chat_provider_raw_to_hub_response_semantic<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/openai_chat/openai_chat_codec.rs</small> | `v3.protocol_normalization_tool_governance_boundary` |
| `v3-protocol-boundary-resp-02` | `V3HubRespInbound02Normalized` → `V3HubRespChatProcess03Governed` | anchored | duplicate_response_tool_identity_preserves_function_and_custom_calls<br/><small>routecodex-v3-runtime/tests/hub_relay_response_semantics.rs</small> | govern_v3_hub_relay_response<br/><small>routecodex-v3-runtime/src/hub_v1/resp_chat_process_03_governed.rs</small> | `v3.protocol_normalization_tool_governance_boundary` |
| `v3-protocol-boundary-compat-01` | `HubReqOutbound05ProviderSemantic` → `ProviderReqCompat06ProviderCompat` | anchored | all_adjacent_builders_form_the_fixed_typed_topology<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/tests.rs</small> | build_provider_req_compat_06_from_v3_hub_req_outbound_07<br/><small>routecodex-v3-runtime/src/hub_v1/provider_req_compat_06_provider_compat.rs</small> | `v3.protocol_normalization_tool_governance_boundary` |
| `v3-protocol-boundary-compat-02` | `ProviderRespInbound01Raw` → `ProviderRespCompat02ProviderCompat` | anchored | all_adjacent_builders_form_the_fixed_typed_topology<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/tests.rs</small> | build_provider_resp_compat_02_from_v3_provider_resp_inbound_01<br/><small>routecodex-v3-runtime/src/hub_v1/provider_resp_compat_02_provider_compat.rs</small> | `v3.protocol_normalization_tool_governance_boundary` |

## v3.selected_provider_model_binding

Target selection freezes provider/model truth; one shared Rust binding block projects selected wire_model for Direct and Relay; Provider12 validates equality and never repairs.

Owner feature: `v3.route_selected_provider_model_binding`
Manifest: `docs/architecture/manifests/v3.selected_provider_model_binding.mainline.yml`

```mermaid
flowchart TD
  subgraph c_59_v3_selected_provider_model_binding_m_provider_compat_core["provider-compat-core"]
    c_59_v3_selected_provider_model_binding_6["provider-compat-core<br/>run_req_outbound_stage3_compat<br/><small>provider-compat-core/src/lib.rs</small>"]
  end
  subgraph c_59_v3_selected_provider_model_binding_m_v3_provider_responses["v3-provider-responses"]
    c_59_v3_selected_provider_model_binding_3["v3-provider-responses<br/>build_v3_provider_12_responses_wire_payload_with_registry_for_endpoint<br/><small>routecodex-v3-provider-responses/src/wire.rs</small>"]
  end
  subgraph c_59_v3_selected_provider_model_binding_m_v3_runtime["v3-runtime"]
    c_59_v3_selected_provider_model_binding_0["v3-runtime<br/>project_responses_direct_standard_request<br/><small>routecodex-v3-runtime/src/hooks.rs</small>"]
    c_59_v3_selected_provider_model_binding_1["v3-runtime<br/>bind_v3_selected_provider_model<br/><small>routecodex-v3-runtime/src/selected_provider_model_binding.rs</small>"]
    c_59_v3_selected_provider_model_binding_2["v3-runtime<br/>finish_responses_direct_provider_wire<br/><small>routecodex-v3-runtime/src/hooks.rs</small>"]
  end
  subgraph c_59_v3_selected_provider_model_binding_m_v3_runtime__hub_v1["v3-runtime::hub_v1"]
    c_59_v3_selected_provider_model_binding_4["v3-runtime::hub_v1<br/>project_v3_operation_runner_standard_provider_request<br/><small>routecodex-v3-runtime/src/hub_v1/req_outbound_07_provider_semantic.rs</small>"]
    c_59_v3_selected_provider_model_binding_5["v3-runtime::hub_v1<br/>apply_v3_provider_req_compat_to_provider_payload<br/><small>routecodex-v3-runtime/src/hub_v1/provider_req_compat_06_provider_compat.rs</small>"]
  end
  c_59_v3_selected_provider_model_binding_0 -->|v3-model-bind-01<br/>V3Target10ConcreteProviderSelected → V3SelectedProviderModelBindingBlock| c_59_v3_selected_provider_model_binding_1
  c_59_v3_selected_provider_model_binding_2 -->|v3-model-bind-02<br/>V3SelectedProviderModelBindingBlock → V3Provider12ResponsesWirePayload| c_59_v3_selected_provider_model_binding_3
  c_59_v3_selected_provider_model_binding_4 -->|v3-model-bind-03<br/>V3HubReqOutbound07ProviderSemantic → V3SelectedProviderModelBindingBlock| c_59_v3_selected_provider_model_binding_1
  c_59_v3_selected_provider_model_binding_5 -->|v3-model-bind-04<br/>V3SelectedProviderModelBindingBlock → ProviderReqCompat06ProviderCompat| c_59_v3_selected_provider_model_binding_6
```

| Step | Node edge | Status | Caller | Callee | Owner |
| --- | --- | --- | --- | --- | --- |
| `v3-model-bind-01` | `V3Target10ConcreteProviderSelected` → `V3SelectedProviderModelBindingBlock` | anchored | project_responses_direct_standard_request<br/><small>routecodex-v3-runtime/src/hooks.rs</small> | bind_v3_selected_provider_model<br/><small>routecodex-v3-runtime/src/selected_provider_model_binding.rs</small> | `v3.route_selected_provider_model_binding` |
| `v3-model-bind-02` | `V3SelectedProviderModelBindingBlock` → `V3Provider12ResponsesWirePayload` | anchored | finish_responses_direct_provider_wire<br/><small>routecodex-v3-runtime/src/hooks.rs</small> | build_v3_provider_12_responses_wire_payload_with_registry_for_endpoint<br/><small>routecodex-v3-provider-responses/src/wire.rs</small> | `v3.route_selected_provider_model_binding` |
| `v3-model-bind-03` | `V3HubReqOutbound07ProviderSemantic` → `V3SelectedProviderModelBindingBlock` | anchored | project_v3_operation_runner_standard_provider_request<br/><small>routecodex-v3-runtime/src/hub_v1/req_outbound_07_provider_semantic.rs</small> | bind_v3_selected_provider_model<br/><small>routecodex-v3-runtime/src/selected_provider_model_binding.rs</small> | `v3.route_selected_provider_model_binding` |
| `v3-model-bind-04` | `V3SelectedProviderModelBindingBlock` → `ProviderReqCompat06ProviderCompat` | anchored | apply_v3_provider_req_compat_to_provider_payload<br/><small>routecodex-v3-runtime/src/hub_v1/provider_req_compat_06_provider_compat.rs</small> | run_req_outbound_stage3_compat<br/><small>provider-compat-core/src/lib.rs</small> | `v3.route_selected_provider_model_binding` |

## v3.console_request_count_visibility.mainline

One aggregate-owned request counter handle is shared by every listener, and one atomic V3 request identity allocation carries total and local-day counts into both human request and terminal response headlines.

Owner feature: `v3.console_request_count_visibility`
Manifest: `docs/architecture/manifests/v3.console_request_count_visibility.mainline.yml`

```mermaid
flowchart TD
  subgraph c_60_v3_console_request_count_visibility_mainline_m_v3_server["v3-server"]
    c_60_v3_console_request_count_visibility_mainline_0["v3-server<br/>spawn_v3_server_aggregate<br/><small>routecodex-v3-server/src/lib.rs</small>"]
    c_60_v3_console_request_count_visibility_mainline_1["v3-server<br/>V3RequestIdCounter::new<br/><small>routecodex-v3-server/src/lib.rs</small>"]
    c_60_v3_console_request_count_visibility_mainline_2["v3-server<br/>next_v3_console_request_identity<br/><small>routecodex-v3-server/src/request_identity.rs</small>"]
    c_60_v3_console_request_count_visibility_mainline_3["v3-server<br/>V3RequestIdCounter::next_request_identity<br/><small>routecodex-v3-server/src/request_id.rs</small>"]
    c_60_v3_console_request_count_visibility_mainline_4["v3-server<br/>render_v3_request_console_block<br/><small>routecodex-v3-server/src/console/impl_bulk.rs</small>"]
    c_60_v3_console_request_count_visibility_mainline_5["v3-server<br/>format_v3_console_request_count<br/><small>routecodex-v3-server/src/console/impl_bulk.rs</small>"]
    c_60_v3_console_request_count_visibility_mainline_6["v3-server<br/>render_v3_response_console_block<br/><small>routecodex-v3-server/src/console/impl_bulk.rs</small>"]
  end
  c_60_v3_console_request_count_visibility_mainline_0 -->|v3-console-count-01<br/>V3RequestCounter01AggregateOwned → V3RequestCounter02ListenerShared| c_60_v3_console_request_count_visibility_mainline_1
  c_60_v3_console_request_count_visibility_mainline_2 -->|v3-console-count-02<br/>V3RequestCounter02ListenerShared → V3RequestIdentity03Allocated| c_60_v3_console_request_count_visibility_mainline_3
  c_60_v3_console_request_count_visibility_mainline_4 -->|v3-console-count-03<br/>V3RequestIdentity03Allocated → V3ConsoleReq02HumanBlock| c_60_v3_console_request_count_visibility_mainline_5
  c_60_v3_console_request_count_visibility_mainline_6 -->|v3-console-count-04<br/>V3RequestIdentity03Allocated → V3ConsoleResp03HumanBlock| c_60_v3_console_request_count_visibility_mainline_5
```

| Step | Node edge | Status | Caller | Callee | Owner |
| --- | --- | --- | --- | --- | --- |
| `v3-console-count-01` | `V3RequestCounter01AggregateOwned` → `V3RequestCounter02ListenerShared` | anchored | spawn_v3_server_aggregate<br/><small>routecodex-v3-server/src/lib.rs</small> | V3RequestIdCounter::new<br/><small>routecodex-v3-server/src/lib.rs</small> | `v3.console_request_count_visibility` |
| `v3-console-count-02` | `V3RequestCounter02ListenerShared` → `V3RequestIdentity03Allocated` | anchored | next_v3_console_request_identity<br/><small>routecodex-v3-server/src/request_identity.rs</small> | V3RequestIdCounter::next_request_identity<br/><small>routecodex-v3-server/src/request_id.rs</small> | `v3.console_request_count_visibility` |
| `v3-console-count-03` | `V3RequestIdentity03Allocated` → `V3ConsoleReq02HumanBlock` | anchored | render_v3_request_console_block<br/><small>routecodex-v3-server/src/console/impl_bulk.rs</small> | format_v3_console_request_count<br/><small>routecodex-v3-server/src/console/impl_bulk.rs</small> | `v3.console_request_count_visibility` |
| `v3-console-count-04` | `V3RequestIdentity03Allocated` → `V3ConsoleResp03HumanBlock` | anchored | render_v3_response_console_block<br/><small>routecodex-v3-server/src/console/impl_bulk.rs</small> | format_v3_console_request_count<br/><small>routecodex-v3-server/src/console/impl_bulk.rs</small> | `v3.console_request_count_visibility` |

## v3.console_human_readable_layering.mainline

Runtime-created route/provider failure observations flow through diagnostic side-channel sinks to Server-owned realtime human console projection; the Direct Responses SSE observer records explicit provider reasons and typed terminal facts before governance, and a missing reason is inferred only from the governed sealed result that reaches attempt settlement. Direct JSON reasons come from record_direct_responses_payload_observation selected by provider protocol and v3_direct_responses_finish_reason selected by entry protocol, consumed by merge_v3_runtime_stream_observation and enrich_v3_direct_observability_from_frame without client-byte mutation. Other Direct protocols retain generic observation and normalized rendering.

Owner feature: `v3.console_human_readable_layering`
Manifest: `docs/architecture/manifests/v3.console_human_readable_layering.mainline.yml`

```mermaid
flowchart TD
  subgraph c_61_v3_console_human_readable_layering_mainline_m_v3_runtime["v3-runtime"]
    c_61_v3_console_human_readable_layering_mainline_4["v3-runtime<br/>publish_v3_direct_provider_failure_event<br/><small>routecodex-v3-runtime/src/kernel.rs</small>"]
    c_61_v3_console_human_readable_layering_mainline_5["v3-runtime<br/>V3RuntimeProviderFailureEventSink<br/><small>routecodex-v3-runtime/src/kernel.rs</small>"]
    c_61_v3_console_human_readable_layering_mainline_6["v3-runtime<br/>execute_v3_responses_direct_runtime_kernel_core<br/><small>routecodex-v3-runtime/src/kernel.rs</small>"]
    c_61_v3_console_human_readable_layering_mainline_7["v3-runtime<br/>V3RuntimeRouteSelectionEventSink<br/><small>routecodex-v3-runtime/src/kernel.rs</small>"]
    c_61_v3_console_human_readable_layering_mainline_12["v3-runtime<br/>execute_v3_responses_direct_runtime_kernel_with_refill<br/><small>routecodex-v3-runtime/src/kernel/direct_kernel_entrypoints.rs</small>"]
  end
  subgraph c_61_v3_console_human_readable_layering_mainline_m_v3_runtime__hub_v1["v3-runtime::hub_v1"]
    c_61_v3_console_human_readable_layering_mainline_0["v3-runtime::hub_v1<br/>handle_provider_failure_with_response_code_and_active_keys<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_runtime_shared.rs</small>"]
    c_61_v3_console_human_readable_layering_mainline_1["v3-runtime::hub_v1<br/>V3RuntimeProviderFailureEventSink<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_relay_types.rs</small>"]
    c_61_v3_console_human_readable_layering_mainline_2["v3-runtime::hub_v1<br/>execute_v3_responses_relay_runtime_inner<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_relay_runtime_inner.rs</small>"]
    c_61_v3_console_human_readable_layering_mainline_3["v3-runtime::hub_v1<br/>V3RuntimeRouteSelectionEventSink<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_relay_types.rs</small>"]
    c_61_v3_console_human_readable_layering_mainline_13["v3-runtime::hub_v1<br/>record_direct_responses_finish_reason<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_relay_types.rs</small>"]
  end
  subgraph c_61_v3_console_human_readable_layering_mainline_m_v3_server["v3-server"]
    c_61_v3_console_human_readable_layering_mainline_8["v3-server<br/>build_v3_route_selection_event_sink<br/><small>routecodex-v3-server/src/console/impl_bulk.rs</small>"]
    c_61_v3_console_human_readable_layering_mainline_9["v3-server<br/>emit_v3_request_route_hit_console_line_for_observability<br/><small>routecodex-v3-server/src/console/impl_bulk.rs</small>"]
    c_61_v3_console_human_readable_layering_mainline_10["v3-server<br/>build_v3_provider_failure_event_sink<br/><small>routecodex-v3-server/src/console/impl_bulk.rs</small>"]
    c_61_v3_console_human_readable_layering_mainline_11["v3-server<br/>emit_v3_provider_failure_console_event<br/><small>routecodex-v3-server/src/console/impl_bulk.rs</small>"]
  end
  c_61_v3_console_human_readable_layering_mainline_0 -->|v3-console-realtime-01<br/>V3RuntimeProviderFailureObservation → V3RuntimeProviderFailureEventSink| c_61_v3_console_human_readable_layering_mainline_1
  c_61_v3_console_human_readable_layering_mainline_2 -->|v3-console-realtime-02<br/>V3RuntimeRouteSelectionObservation → V3RuntimeRouteSelectionEventSink| c_61_v3_console_human_readable_layering_mainline_3
  c_61_v3_console_human_readable_layering_mainline_4 -->|v3-console-realtime-03<br/>V3RuntimeProviderFailureObservation → V3RuntimeProviderFailureEventSink| c_61_v3_console_human_readable_layering_mainline_5
  c_61_v3_console_human_readable_layering_mainline_6 -->|v3-console-realtime-04<br/>V3RuntimeRouteSelectionObservation → V3RuntimeRouteSelectionEventSink| c_61_v3_console_human_readable_layering_mainline_7
  c_61_v3_console_human_readable_layering_mainline_8 -->|v3-console-realtime-05<br/>V3RuntimeRouteSelectionEventSink → V3ConsoleReq02HumanBlock| c_61_v3_console_human_readable_layering_mainline_9
  c_61_v3_console_human_readable_layering_mainline_10 -->|v3-console-realtime-06<br/>V3RuntimeProviderFailureEventSink → V3ConsoleProvider04ExceptionalBlock| c_61_v3_console_human_readable_layering_mainline_11
  c_61_v3_console_human_readable_layering_mainline_12 -->|v3-console-realtime-07<br/>V3DirectGovernedSseResult → V3RuntimeStreamObservation| c_61_v3_console_human_readable_layering_mainline_13
```

| Step | Node edge | Status | Caller | Callee | Owner |
| --- | --- | --- | --- | --- | --- |
| `v3-console-realtime-01` | `V3RuntimeProviderFailureObservation` → `V3RuntimeProviderFailureEventSink` | anchored | handle_provider_failure_with_response_code_and_active_keys<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_runtime_shared.rs</small> | V3RuntimeProviderFailureEventSink<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_relay_types.rs</small> | `v3.console_human_readable_layering` |
| `v3-console-realtime-02` | `V3RuntimeRouteSelectionObservation` → `V3RuntimeRouteSelectionEventSink` | anchored | execute_v3_responses_relay_runtime_inner<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_relay_runtime_inner.rs</small> | V3RuntimeRouteSelectionEventSink<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_relay_types.rs</small> | `v3.console_human_readable_layering` |
| `v3-console-realtime-03` | `V3RuntimeProviderFailureObservation` → `V3RuntimeProviderFailureEventSink` | anchored | publish_v3_direct_provider_failure_event<br/><small>routecodex-v3-runtime/src/kernel.rs</small> | V3RuntimeProviderFailureEventSink<br/><small>routecodex-v3-runtime/src/kernel.rs</small> | `v3.console_human_readable_layering` |
| `v3-console-realtime-04` | `V3RuntimeRouteSelectionObservation` → `V3RuntimeRouteSelectionEventSink` | anchored | execute_v3_responses_direct_runtime_kernel_core<br/><small>routecodex-v3-runtime/src/kernel.rs</small> | V3RuntimeRouteSelectionEventSink<br/><small>routecodex-v3-runtime/src/kernel.rs</small> | `v3.console_human_readable_layering` |
| `v3-console-realtime-05` | `V3RuntimeRouteSelectionEventSink` → `V3ConsoleReq02HumanBlock` | anchored | build_v3_route_selection_event_sink<br/><small>routecodex-v3-server/src/console/impl_bulk.rs</small> | emit_v3_request_route_hit_console_line_for_observability<br/><small>routecodex-v3-server/src/console/impl_bulk.rs</small> | `v3.console_human_readable_layering` |
| `v3-console-realtime-06` | `V3RuntimeProviderFailureEventSink` → `V3ConsoleProvider04ExceptionalBlock` | anchored | build_v3_provider_failure_event_sink<br/><small>routecodex-v3-server/src/console/impl_bulk.rs</small> | emit_v3_provider_failure_console_event<br/><small>routecodex-v3-server/src/console/impl_bulk.rs</small> | `v3.console_human_readable_layering` |
| `v3-console-realtime-07` | `V3DirectGovernedSseResult` → `V3RuntimeStreamObservation` | anchored | execute_v3_responses_direct_runtime_kernel_with_refill<br/><small>routecodex-v3-runtime/src/kernel/direct_kernel_entrypoints.rs</small> | record_direct_responses_finish_reason<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_relay_types.rs</small> | `v3.console_human_readable_layering` |

## v3.runtime_timing_observability.mainline

Responses Direct/Relay Runtime starts one monotonic state, accumulates every provider attempt, publishes only at successful whole-attempt closeout, and exposes a read-only Server projection. Direct SSE frame terminals close external time without finalizing the runtime before collector admission and sealing.

Owner feature: `v3.runtime_timing_observability`
Manifest: `docs/architecture/manifests/v3.runtime_timing_observability.mainline.yml`

```mermaid
flowchart TD
  subgraph c_62_v3_runtime_timing_observability_mainline_m_v3_runtime["v3-runtime"]
    c_62_v3_runtime_timing_observability_mainline_1["v3-runtime<br/>start_external<br/><small>routecodex-v3-runtime/src/runtime_timing.rs</small>"]
    c_62_v3_runtime_timing_observability_mainline_2["v3-runtime<br/>finish_external<br/><small>routecodex-v3-runtime/src/runtime_timing.rs</small>"]
    c_62_v3_runtime_timing_observability_mainline_3["v3-runtime<br/>finish_runtime<br/><small>routecodex-v3-runtime/src/runtime_timing.rs</small>"]
    c_62_v3_runtime_timing_observability_mainline_7["v3-runtime<br/>execute_v3_responses_direct_runtime_kernel_core<br/><small>routecodex-v3-runtime/src/kernel.rs</small>"]
    c_62_v3_runtime_timing_observability_mainline_10["v3-runtime<br/>wrap_direct_sse_provider_event_json_observation_stream<br/><small>routecodex-v3-runtime/src/kernel.rs</small>"]
    c_62_v3_runtime_timing_observability_mainline_11["v3-runtime<br/>finish_v3_direct_runtime_timing<br/><small>routecodex-v3-runtime/src/kernel/direct_runtime_timing.rs</small>"]
    c_62_v3_runtime_timing_observability_mainline_12["v3-runtime<br/>with_additional_attempts<br/><small>routecodex-v3-runtime/src/runtime_timing.rs</small>"]
    c_62_v3_runtime_timing_observability_mainline_15["v3-runtime<br/>execute_v3_responses_direct_runtime_kernel_with_refill<br/><small>routecodex-v3-runtime/src/kernel/direct_kernel_entrypoints.rs</small>"]
  end
  subgraph c_62_v3_runtime_timing_observability_mainline_m_v3_runtime__hub_v1["v3-runtime::hub_v1"]
    c_62_v3_runtime_timing_observability_mainline_0["v3-runtime::hub_v1<br/>execute_v3_responses_relay_runtime_inner<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_relay_runtime_inner.rs</small>"]
    c_62_v3_runtime_timing_observability_mainline_4["v3-runtime::hub_v1<br/>record_timing<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_relay_types.rs</small>"]
    c_62_v3_runtime_timing_observability_mainline_14["v3-runtime::hub_v1<br/>execute_v3_responses_relay_runtime_with_default_transport_health<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_relay_runtime.rs</small>"]
    c_62_v3_runtime_timing_observability_mainline_16["v3-runtime::hub_v1<br/>merge_snapshot<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_relay_types.rs</small>"]
  end
  subgraph c_62_v3_runtime_timing_observability_mainline_m_v3_server["v3-server"]
    c_62_v3_runtime_timing_observability_mainline_5["v3-server<br/>complete_relay_sse<br/><small>routecodex-v3-server/src/console/impl_bulk.rs</small>"]
    c_62_v3_runtime_timing_observability_mainline_6["v3-server<br/>merge_v3_runtime_stream_observation<br/><small>routecodex-v3-server/src/console/impl_bulk.rs</small>"]
    c_62_v3_runtime_timing_observability_mainline_8["v3-server<br/>emit_relay_sse_complete_console_lines<br/><small>routecodex-v3-server/src/console/impl_bulk.rs</small>"]
    c_62_v3_runtime_timing_observability_mainline_9["v3-server<br/>emit_v3_request_complete_console_line<br/><small>routecodex-v3-server/src/console/impl_bulk.rs</small>"]
    c_62_v3_runtime_timing_observability_mainline_13["v3-server<br/>execute_responses_direct_server_outcome_inner<br/><small>routecodex-v3-server/src/responses_direct_server_outcome.rs</small>"]
  end
  c_62_v3_runtime_timing_observability_mainline_0 -->|v3-runtime-timing-01<br/>V3RuntimeTimingStart → V3RuntimeTimingExternalAttempt| c_62_v3_runtime_timing_observability_mainline_1
  c_62_v3_runtime_timing_observability_mainline_0 -->|v3-runtime-timing-02<br/>V3RuntimeTimingExternalAttempt → V3RuntimeTimingExternalComplete| c_62_v3_runtime_timing_observability_mainline_2
  c_62_v3_runtime_timing_observability_mainline_0 -->|v3-runtime-timing-03<br/>V3RuntimeTimingExternalComplete → V3RuntimeTimingExternalAttempt| c_62_v3_runtime_timing_observability_mainline_1
  c_62_v3_runtime_timing_observability_mainline_0 -->|v3-runtime-timing-04<br/>V3RuntimeTimingExternalComplete → V3RuntimeTimingTerminal| c_62_v3_runtime_timing_observability_mainline_3
  c_62_v3_runtime_timing_observability_mainline_0 -->|v3-runtime-timing-05<br/>V3RuntimeTimingTerminal → V3RuntimeTimingStreamObservation| c_62_v3_runtime_timing_observability_mainline_4
  c_62_v3_runtime_timing_observability_mainline_5 -->|v3-runtime-timing-06<br/>V3RuntimeTimingStreamObservation → V3RuntimeTimingServerProjection| c_62_v3_runtime_timing_observability_mainline_6
  c_62_v3_runtime_timing_observability_mainline_7 -->|v3-runtime-timing-07<br/>V3RuntimeTimingTerminal → V3RuntimeTimingObservability| c_62_v3_runtime_timing_observability_mainline_3
  c_62_v3_runtime_timing_observability_mainline_8 -->|v3-runtime-timing-08<br/>V3RuntimeTimingObservability → V3RuntimeTimingServerProjection| c_62_v3_runtime_timing_observability_mainline_9
  c_62_v3_runtime_timing_observability_mainline_7 -->|v3-runtime-timing-09<br/>V3RuntimeTimingStart → V3RuntimeTimingExternalAttempt| c_62_v3_runtime_timing_observability_mainline_1
  c_62_v3_runtime_timing_observability_mainline_10 -->|v3-runtime-timing-10<br/>V3RuntimeTimingExternalAttempt → V3RuntimeTimingExternalComplete| c_62_v3_runtime_timing_observability_mainline_2
  c_62_v3_runtime_timing_observability_mainline_11 -->|v3-runtime-timing-11<br/>V3RuntimeTimingExternalComplete → V3RuntimeTimingTerminal| c_62_v3_runtime_timing_observability_mainline_3
  c_62_v3_runtime_timing_observability_mainline_11 -->|v3-runtime-timing-12<br/>V3RuntimeTimingTerminal → V3RuntimeTimingStreamObservation| c_62_v3_runtime_timing_observability_mainline_4
  c_62_v3_runtime_timing_observability_mainline_7 -->|v3-runtime-timing-13<br/>V3RuntimeTimingExternalComplete → V3RuntimeTimingProtocolHandoff| c_62_v3_runtime_timing_observability_mainline_12
  c_62_v3_runtime_timing_observability_mainline_13 -->|v3-runtime-timing-14<br/>V3RuntimeTimingProtocolHandoff → V3RuntimeTimingExternalAttempt| c_62_v3_runtime_timing_observability_mainline_14
  c_62_v3_runtime_timing_observability_mainline_15 -->|v3-runtime-timing-refill-summary<br/>V3RuntimeTimingTerminal → V3RuntimeTimingStreamObservation| c_62_v3_runtime_timing_observability_mainline_16
```

| Step | Node edge | Status | Caller | Callee | Owner |
| --- | --- | --- | --- | --- | --- |
| `v3-runtime-timing-01` | `V3RuntimeTimingStart` → `V3RuntimeTimingExternalAttempt` | anchored | execute_v3_responses_relay_runtime_inner<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_relay_runtime_inner.rs</small> | start_external<br/><small>routecodex-v3-runtime/src/runtime_timing.rs</small> | `v3.runtime_timing_observability` |
| `v3-runtime-timing-02` | `V3RuntimeTimingExternalAttempt` → `V3RuntimeTimingExternalComplete` | anchored | execute_v3_responses_relay_runtime_inner<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_relay_runtime_inner.rs</small> | finish_external<br/><small>routecodex-v3-runtime/src/runtime_timing.rs</small> | `v3.runtime_timing_observability` |
| `v3-runtime-timing-03` | `V3RuntimeTimingExternalComplete` → `V3RuntimeTimingExternalAttempt` | anchored | execute_v3_responses_relay_runtime_inner<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_relay_runtime_inner.rs</small> | start_external<br/><small>routecodex-v3-runtime/src/runtime_timing.rs</small> | `v3.runtime_timing_observability` |
| `v3-runtime-timing-04` | `V3RuntimeTimingExternalComplete` → `V3RuntimeTimingTerminal` | anchored | execute_v3_responses_relay_runtime_inner<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_relay_runtime_inner.rs</small> | finish_runtime<br/><small>routecodex-v3-runtime/src/runtime_timing.rs</small> | `v3.runtime_timing_observability` |
| `v3-runtime-timing-05` | `V3RuntimeTimingTerminal` → `V3RuntimeTimingStreamObservation` | anchored | execute_v3_responses_relay_runtime_inner<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_relay_runtime_inner.rs</small> | record_timing<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_relay_types.rs</small> | `v3.runtime_timing_observability` |
| `v3-runtime-timing-06` | `V3RuntimeTimingStreamObservation` → `V3RuntimeTimingServerProjection` | anchored | complete_relay_sse<br/><small>routecodex-v3-server/src/console/impl_bulk.rs</small> | merge_v3_runtime_stream_observation<br/><small>routecodex-v3-server/src/console/impl_bulk.rs</small> | `v3.runtime_timing_observability` |
| `v3-runtime-timing-07` | `V3RuntimeTimingTerminal` → `V3RuntimeTimingObservability` | anchored | execute_v3_responses_direct_runtime_kernel_core<br/><small>routecodex-v3-runtime/src/kernel.rs</small> | finish_runtime<br/><small>routecodex-v3-runtime/src/runtime_timing.rs</small> | `v3.runtime_timing_observability` |
| `v3-runtime-timing-08` | `V3RuntimeTimingObservability` → `V3RuntimeTimingServerProjection` | anchored | emit_relay_sse_complete_console_lines<br/><small>routecodex-v3-server/src/console/impl_bulk.rs</small> | emit_v3_request_complete_console_line<br/><small>routecodex-v3-server/src/console/impl_bulk.rs</small> | `v3.runtime_timing_observability` |
| `v3-runtime-timing-09` | `V3RuntimeTimingStart` → `V3RuntimeTimingExternalAttempt` | anchored | execute_v3_responses_direct_runtime_kernel_core<br/><small>routecodex-v3-runtime/src/kernel.rs</small> | start_external<br/><small>routecodex-v3-runtime/src/runtime_timing.rs</small> | `v3.runtime_timing_observability` |
| `v3-runtime-timing-10` | `V3RuntimeTimingExternalAttempt` → `V3RuntimeTimingExternalComplete` | anchored | wrap_direct_sse_provider_event_json_observation_stream<br/><small>routecodex-v3-runtime/src/kernel.rs</small> | finish_external<br/><small>routecodex-v3-runtime/src/runtime_timing.rs</small> | `v3.runtime_timing_observability` |
| `v3-runtime-timing-11` | `V3RuntimeTimingExternalComplete` → `V3RuntimeTimingTerminal` | anchored | finish_v3_direct_runtime_timing<br/><small>routecodex-v3-runtime/src/kernel/direct_runtime_timing.rs</small> | finish_runtime<br/><small>routecodex-v3-runtime/src/runtime_timing.rs</small> | `v3.runtime_timing_observability` |
| `v3-runtime-timing-12` | `V3RuntimeTimingTerminal` → `V3RuntimeTimingStreamObservation` | anchored | finish_v3_direct_runtime_timing<br/><small>routecodex-v3-runtime/src/kernel/direct_runtime_timing.rs</small> | record_timing<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_relay_types.rs</small> | `v3.runtime_timing_observability` |
| `v3-runtime-timing-13` | `V3RuntimeTimingExternalComplete` → `V3RuntimeTimingProtocolHandoff` | anchored | execute_v3_responses_direct_runtime_kernel_core<br/><small>routecodex-v3-runtime/src/kernel.rs</small> | with_additional_attempts<br/><small>routecodex-v3-runtime/src/runtime_timing.rs</small> | `v3.runtime_timing_observability` |
| `v3-runtime-timing-14` | `V3RuntimeTimingProtocolHandoff` → `V3RuntimeTimingExternalAttempt` | anchored | execute_responses_direct_server_outcome_inner<br/><small>routecodex-v3-server/src/responses_direct_server_outcome.rs</small> | execute_v3_responses_relay_runtime_with_default_transport_health<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_relay_runtime.rs</small> | `v3.runtime_timing_observability` |
| `v3-runtime-timing-refill-summary` | `V3RuntimeTimingTerminal` → `V3RuntimeTimingStreamObservation` | anchored | execute_v3_responses_direct_runtime_kernel_with_refill<br/><small>routecodex-v3-runtime/src/kernel/direct_kernel_entrypoints.rs</small> | merge_snapshot<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_relay_types.rs</small> | `v3.runtime_timing_observability` |

## v3.responses_session_admission

Parsed requests independently enter Runtime regardless of matching session or conversation. Explicit maintenance controls new dispatch; each response retains its own activity and front-flush custody.

Owner feature: `v3.responses_session_inflight_admission`
Manifest: `docs/architecture/manifests/v3.responses_session_admission.mainline.yml`

```mermaid
flowchart TD
  subgraph c_63_v3_responses_session_admission_m_v3_server["v3-server"]
    c_63_v3_responses_session_admission_0["v3-server<br/>pending_model_request<br/><small>routecodex-v3-server/src/lib.rs</small>"]
    c_63_v3_responses_session_admission_1["v3-server<br/>pending_endpoint_after_json_parse<br/><small>routecodex-v3-server/src/endpoint_handlers.rs</small>"]
  end
  c_63_v3_responses_session_admission_0 -->|v3-responses-independent-dispatch-01<br/>V3Server03HttpRequestRaw → V3ServerRespOutbound06ClientFrame| c_63_v3_responses_session_admission_1
```

| Step | Node edge | Status | Caller | Callee | Owner |
| --- | --- | --- | --- | --- | --- |
| `v3-responses-independent-dispatch-01` | `V3Server03HttpRequestRaw` → `V3ServerRespOutbound06ClientFrame` | anchored | pending_model_request<br/><small>routecodex-v3-server/src/lib.rs</small> | pending_endpoint_after_json_parse<br/><small>routecodex-v3-server/src/endpoint_handlers.rs</small> | `v3.responses_session_inflight_admission` |

## v3.sse.http_keepalive_boundary

Successful Direct and Relay Responses SSE adds transport-only initial and idle comments after client semantic projection; Error06 keeps event error as its first frame, and EOF/error/drop ends scheduling.

Owner feature: `v3.sse_http_keepalive_boundary`
Manifest: `docs/architecture/manifests/v3.sse.http_keepalive.mainline.yml`

```mermaid
flowchart TD
  subgraph c_64_v3_sse_http_keepalive_boundary_m_routecodex_v3_sse["routecodex-v3-sse"]
    c_64_v3_sse_http_keepalive_boundary_1["routecodex-v3-sse<br/>build_v3_sse_transport_out_04_keepalive_comment<br/><small>routecodex-v3-sse/src/lib.rs</small>"]
  end
  subgraph c_64_v3_sse_http_keepalive_boundary_m_v3_server["v3-server"]
    c_64_v3_sse_http_keepalive_boundary_0["v3-server<br/>v3_io_sse_body<br/><small>routecodex-v3-server/src/frame_builders.rs</small>"]
  end
  c_64_v3_sse_http_keepalive_boundary_0 -->|v3-sse-http-keepalive-01<br/>V3SseTransportOut04EncodedChunk → V3ServerRespOutbound06ClientFrame| c_64_v3_sse_http_keepalive_boundary_1
```

| Step | Node edge | Status | Caller | Callee | Owner |
| --- | --- | --- | --- | --- | --- |
| `v3-sse-http-keepalive-01` | `V3SseTransportOut04EncodedChunk` → `V3ServerRespOutbound06ClientFrame` | anchored | v3_io_sse_body<br/><small>routecodex-v3-server/src/frame_builders.rs</small> | build_v3_sse_transport_out_04_keepalive_comment<br/><small>routecodex-v3-sse/src/lib.rs</small> | `v3.sse_http_keepalive_boundary` |

## v3.client_sse_head_commit

A streamed client request commits the HTTP SSE response head and transport keepalives at the Server boundary while the Runtime still buffers the full provider attempt. Exec replacement pauses new dispatch without draining accepted business responses; replacement may interrupt their transports detectably without fabricated completion or RCC replay.

Owner feature: `v3.client_sse_head_commit`
Manifest: `docs/architecture/manifests/v3.client_sse_head_commit.mainline.yml`

```mermaid
flowchart TD
  subgraph c_65_v3_client_sse_head_commit_m_v3_server["v3-server"]
    c_65_v3_client_sse_head_commit_0["v3-server<br/>pending_model_request<br/><small>routecodex-v3-server/src/lib.rs</small>"]
    c_65_v3_client_sse_head_commit_1["v3-server<br/>accept_v3_client_sse_transport<br/><small>routecodex-v3-server/src/client_sse_transport.rs</small>"]
    c_65_v3_client_sse_head_commit_2["v3-server<br/>hold_response_body_request_activity_permit<br/><small>routecodex-v3-server/src/session_admission.rs</small>"]
    c_65_v3_client_sse_head_commit_3["v3-server<br/>V3StableFrontSocket::hold_activity_until_flush<br/><small>routecodex-v3-server/src/restart_handoff.rs</small>"]
    c_65_v3_client_sse_head_commit_4["v3-server<br/>V3StableFrontSocket::spawn<br/><small>routecodex-v3-server/src/restart_handoff.rs</small>"]
    c_65_v3_client_sse_head_commit_5["v3-server<br/>write_front_command<br/><small>routecodex-v3-server/src/restart_handoff.rs</small>"]
    c_65_v3_client_sse_head_commit_6["v3-server<br/>record_disconnect<br/><small>routecodex-v3-server/src/client_sse_transport.rs</small>"]
    c_65_v3_client_sse_head_commit_7["v3-server<br/>record_v3_transport_disconnect_cancelled<br/><small>routecodex-v3-server/src/endpoint_handlers.rs</small>"]
  end
  c_65_v3_client_sse_head_commit_0 -->|v3-client-sse-head-commit-01<br/>V3ServerSseHeadCommit01ClientHead → V3ServerRespOutbound06ClientFrame| c_65_v3_client_sse_head_commit_1
  c_65_v3_client_sse_head_commit_2 -->|v3-client-body-eof-front-held<br/>V3ServerRespOutbound06ClientFrame → V3FrontClientBodyEofHeld| c_65_v3_client_sse_head_commit_3
  c_65_v3_client_sse_head_commit_4 -->|v3-client-front-flush-completed<br/>V3FrontClientBodyEofHeld → V3Front08ClientTerminalOrError| c_65_v3_client_sse_head_commit_5
  c_65_v3_client_sse_head_commit_6 -->|v3-client-pending-disconnect-terminal<br/>V3ServerRespOutbound06ClientFrame → V3Front08ClientTerminalOrError| c_65_v3_client_sse_head_commit_7
```

| Step | Node edge | Status | Caller | Callee | Owner |
| --- | --- | --- | --- | --- | --- |
| `v3-client-sse-head-commit-01` | `V3ServerSseHeadCommit01ClientHead` → `V3ServerRespOutbound06ClientFrame` | anchored | pending_model_request<br/><small>routecodex-v3-server/src/lib.rs</small> | accept_v3_client_sse_transport<br/><small>routecodex-v3-server/src/client_sse_transport.rs</small> | `v3.client_sse_head_commit` |
| `v3-client-body-eof-front-held` | `V3ServerRespOutbound06ClientFrame` → `V3FrontClientBodyEofHeld` | anchored | hold_response_body_request_activity_permit<br/><small>routecodex-v3-server/src/session_admission.rs</small> | V3StableFrontSocket::hold_activity_until_flush<br/><small>routecodex-v3-server/src/restart_handoff.rs</small> | `v3.client_sse_head_commit` |
| `v3-client-front-flush-completed` | `V3FrontClientBodyEofHeld` → `V3Front08ClientTerminalOrError` | anchored | V3StableFrontSocket::spawn<br/><small>routecodex-v3-server/src/restart_handoff.rs</small> | write_front_command<br/><small>routecodex-v3-server/src/restart_handoff.rs</small> | `v3.client_sse_head_commit` |
| `v3-client-pending-disconnect-terminal` | `V3ServerRespOutbound06ClientFrame` → `V3Front08ClientTerminalOrError` | anchored | record_disconnect<br/><small>routecodex-v3-server/src/client_sse_transport.rs</small> | record_v3_transport_disconnect_cancelled<br/><small>routecodex-v3-server/src/endpoint_handlers.rs</small> | `v3.client_sse_head_commit` |

## v3.provider_action_gate.mainline

V3 provider action gate serializes provider failure recovery, permit ownership, post-commit SSE success/failure observation, and provider response event-codec terminal evidence; the Server frame owner consumes typed Error01 and performs the sole Error06 client-protocol projection.

Owner feature: `v3.provider_action_gate`
Manifest: `docs/architecture/manifests/v3.provider_action_gate.mainline.yml`

```mermaid
flowchart TD
  subgraph c_66_v3_provider_action_gate_mainline_m_routecodex_v3_protocols["routecodex-v3-protocols"]
    c_66_v3_provider_action_gate_mainline_21["routecodex-v3-protocols<br/>V3ResponsesSseReducerState::apply_event<br/><small>routecodex-v3-protocols/src/sse_trees/responses_sse_tree.rs</small>"]
  end
  subgraph c_66_v3_provider_action_gate_mainline_m_v3_runtime["v3-runtime"]
    c_66_v3_provider_action_gate_mainline_2["v3-runtime<br/>run_v3_relay_provider_failure_policy_with_response_source_and_active_keys<br/><small>routecodex-v3-runtime/src/provider_failure_runtime_policy.rs</small>"]
    c_66_v3_provider_action_gate_mainline_3["v3-runtime<br/>terminal_projection_for<br/><small>routecodex-v3-runtime/src/provider_failure_runtime_policy.rs</small>"]
    c_66_v3_provider_action_gate_mainline_4["v3-runtime<br/>V3ProviderActionGate::record_failure_and_commit_terminal_projection<br/><small>routecodex-v3-runtime/src/provider_action_gate.rs</small>"]
    c_66_v3_provider_action_gate_mainline_5["v3-runtime<br/>V3ProviderActionGate::commit_terminal_generation_locked<br/><small>routecodex-v3-runtime/src/provider_action_gate.rs</small>"]
    c_66_v3_provider_action_gate_mainline_6["v3-runtime<br/>execute_v3_direct_runtime_kernel_core_resident<br/><small>routecodex-v3-runtime/src/kernel/v3_direct_core.rs</small>"]
    c_66_v3_provider_action_gate_mainline_7["v3-runtime<br/>run_v3_direct_provider_failure_policy_with_active_keys_and_dispatch<br/><small>routecodex-v3-runtime/src/kernel/direct_runtime_helpers.rs</small>"]
    c_66_v3_provider_action_gate_mainline_10["v3-runtime<br/>run_v3_direct_provider_failure_policy_inner<br/><small>routecodex-v3-runtime/src/kernel/direct_runtime_helpers.rs</small>"]
    c_66_v3_provider_action_gate_mainline_11["v3-runtime<br/>settle_v3_direct_health_and_successors<br/><small>routecodex-v3-runtime/src/provider_failure_runtime_policy.rs</small>"]
    c_66_v3_provider_action_gate_mainline_12["v3-runtime<br/>V3ProviderFailureRuntimeHealth::record_provider_success_with_business_recovery<br/><small>routecodex-v3-runtime/src/provider_failure_runtime_policy/health.rs</small>"]
    c_66_v3_provider_action_gate_mainline_15["v3-runtime<br/>record_direct_sse_provider_event_json_chunk<br/><small>routecodex-v3-runtime/src/kernel/direct_runtime_helpers_stream.rs</small>"]
  end
  subgraph c_66_v3_provider_action_gate_mainline_m_v3_runtime__hub_v1["v3-runtime::hub_v1"]
    c_66_v3_provider_action_gate_mainline_0["v3-runtime::hub_v1<br/>execute_v3_relay_runtime_core_resident<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_runtime_core.rs</small>"]
    c_66_v3_provider_action_gate_mainline_1["v3-runtime::hub_v1<br/>handle_provider_failure_with_response_code_and_active_keys<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_runtime_shared.rs</small>"]
    c_66_v3_provider_action_gate_mainline_8["v3-runtime::hub_v1<br/>V3UnifiedAttemptSkeleton::settle_attempt_success_full<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/unified_attempt.rs</small>"]
    c_66_v3_provider_action_gate_mainline_9["v3-runtime::hub_v1<br/>V3UnifiedAttemptSkeleton::settle_success<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/unified_attempt.rs</small>"]
    c_66_v3_provider_action_gate_mainline_13["v3-runtime::hub_v1<br/>execute_v3_anthropic_relay_runtime_inner_with_refill<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/anthropic/anthropic_relay_runtime.rs</small>"]
    c_66_v3_provider_action_gate_mainline_14["v3-runtime::hub_v1<br/>execute_v3_relay_runtime_with_chat_process_refill_and_options<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_runtime_core.rs</small>"]
    c_66_v3_provider_action_gate_mainline_16["v3-runtime::hub_v1<br/>classify_v3_provider_sse_json_data<br/><small>routecodex-v3-runtime/src/hub_v1/sse_trees/provider_sse_json_codec.rs</small>"]
    c_66_v3_provider_action_gate_mainline_17["v3-runtime::hub_v1<br/>project_frame<br/><small>routecodex-v3-runtime/src/hub_v1/sse_trees/stream_transducer.rs</small>"]
    c_66_v3_provider_action_gate_mainline_18["v3-runtime::hub_v1<br/>build_v3_hub_resp_inbound_02_from_responses_provider_stream_events<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_relay_runtime/provider_stream_materialization.rs</small>"]
    c_66_v3_provider_action_gate_mainline_19["v3-runtime::hub_v1<br/>observe_v3_runtime_responses_sse_semantic_frame_typed<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_relay_runtime/responses_provider_event_codec.rs</small>"]
    c_66_v3_provider_action_gate_mainline_20["v3-runtime::hub_v1<br/>apply_v3_typed_responses_event<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_relay_runtime/responses_provider_event_codec.rs</small>"]
  end
  c_66_v3_provider_action_gate_mainline_0 -->|v3-provider-action-gate-01<br/>ProviderReqCompat06ProviderCompat → V3Error05ExecutionDecision| c_66_v3_provider_action_gate_mainline_1
  c_66_v3_provider_action_gate_mainline_0 -->|v3-provider-action-gate-02<br/>V3ProviderReqOutbound08WirePayload → V3Error05ExecutionDecision| c_66_v3_provider_action_gate_mainline_1
  c_66_v3_provider_action_gate_mainline_2 -->|v3-provider-action-gate-05<br/>V3Error05ExecutionDecision → V3Error06ClientProjected| c_66_v3_provider_action_gate_mainline_3
  c_66_v3_provider_action_gate_mainline_4 -->|v3-provider-action-gate-06<br/>V3Error05ExecutionDecision → V3ProviderActionGateTerminalCommitted| c_66_v3_provider_action_gate_mainline_5
  c_66_v3_provider_action_gate_mainline_6 -->|v3-provider-action-gate-14<br/>V3Error01SourceRaised → V3Error05ExecutionDecision| c_66_v3_provider_action_gate_mainline_7
  c_66_v3_provider_action_gate_mainline_1 -->|v3-provider-action-gate-15<br/>V3Error01SourceRaised → V3Error05ExecutionDecision| c_66_v3_provider_action_gate_mainline_2
  c_66_v3_provider_action_gate_mainline_1 -->|v3-provider-action-gate-16<br/>V3Error01SourceRaised → V3Error05ExecutionDecision| c_66_v3_provider_action_gate_mainline_2
  c_66_v3_provider_action_gate_mainline_6 -->|v3-provider-action-gate-33<br/>V3ProviderRespInbound01Raw → V3ProviderActionSuccessObserved| c_66_v3_provider_action_gate_mainline_8
  c_66_v3_provider_action_gate_mainline_8 -->|v3-provider-action-gate-34<br/>V3ProviderActionSuccessObserved → V3ProviderActionSuccessRecorded| c_66_v3_provider_action_gate_mainline_9
  c_66_v3_provider_action_gate_mainline_10 -->|v3-provider-action-gate-36<br/>V3ProviderActionFailureObserved → V3ProviderActionFailureRecorded| c_66_v3_provider_action_gate_mainline_11
  c_66_v3_provider_action_gate_mainline_0 -->|v3-provider-action-gate-37<br/>V3ProviderRespInbound01Raw → V3ProviderActionSuccessObserved| c_66_v3_provider_action_gate_mainline_8
  c_66_v3_provider_action_gate_mainline_9 -->|v3-provider-action-gate-38<br/>V3ProviderActionSuccessObserved → V3ProviderActionSuccessRecorded| c_66_v3_provider_action_gate_mainline_12
  c_66_v3_provider_action_gate_mainline_13 -->|v3-provider-action-gate-46<br/>V3AnthropicRelayRuntime → V3RelayCore| c_66_v3_provider_action_gate_mainline_14
  c_66_v3_provider_action_gate_mainline_15 -->|v3-provider-action-gate-48<br/>V3ProviderRespInbound01Raw → V3ProviderResponsesEventCodec| c_66_v3_provider_action_gate_mainline_16
  c_66_v3_provider_action_gate_mainline_15 -->|v3-provider-action-gate-49<br/>V3ProviderResponsesEventCodec → V3ProviderResponsesTerminalOrFailureObserved| c_66_v3_provider_action_gate_mainline_17
  c_66_v3_provider_action_gate_mainline_18 -->|v3-provider-action-gate-50<br/>V3ProviderRespInbound01Raw → V3ProviderResponsesEventCodec| c_66_v3_provider_action_gate_mainline_19
  c_66_v3_provider_action_gate_mainline_20 -->|v3-provider-action-gate-51<br/>V3ProviderResponsesEventCodec → V3ProviderResponsesTerminalOrFailureObserved| c_66_v3_provider_action_gate_mainline_21
```

| Step | Node edge | Status | Caller | Callee | Owner |
| --- | --- | --- | --- | --- | --- |
| `v3-provider-action-gate-01` | `ProviderReqCompat06ProviderCompat` → `V3Error05ExecutionDecision` | anchored | execute_v3_relay_runtime_core_resident<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_runtime_core.rs</small> | handle_provider_failure_with_response_code_and_active_keys<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_runtime_shared.rs</small> | `v3.provider_action_gate` |
| `v3-provider-action-gate-02` | `V3ProviderReqOutbound08WirePayload` → `V3Error05ExecutionDecision` | anchored | execute_v3_relay_runtime_core_resident<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_runtime_core.rs</small> | handle_provider_failure_with_response_code_and_active_keys<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_runtime_shared.rs</small> | `v3.provider_action_gate` |
| `v3-provider-action-gate-05` | `V3Error05ExecutionDecision` → `V3Error06ClientProjected` | anchored | run_v3_relay_provider_failure_policy_with_response_source_and_active_keys<br/><small>routecodex-v3-runtime/src/provider_failure_runtime_policy.rs</small> | terminal_projection_for<br/><small>routecodex-v3-runtime/src/provider_failure_runtime_policy.rs</small> | `v3.provider_action_gate` |
| `v3-provider-action-gate-06` | `V3Error05ExecutionDecision` → `V3ProviderActionGateTerminalCommitted` | anchored | V3ProviderActionGate::record_failure_and_commit_terminal_projection<br/><small>routecodex-v3-runtime/src/provider_action_gate.rs</small> | V3ProviderActionGate::commit_terminal_generation_locked<br/><small>routecodex-v3-runtime/src/provider_action_gate.rs</small> | `v3.provider_action_gate` |
| `v3-provider-action-gate-14` | `V3Error01SourceRaised` → `V3Error05ExecutionDecision` | anchored | execute_v3_direct_runtime_kernel_core_resident<br/><small>routecodex-v3-runtime/src/kernel/v3_direct_core.rs</small> | run_v3_direct_provider_failure_policy_with_active_keys_and_dispatch<br/><small>routecodex-v3-runtime/src/kernel/direct_runtime_helpers.rs</small> | `v3.provider_action_gate` |
| `v3-provider-action-gate-15` | `V3Error01SourceRaised` → `V3Error05ExecutionDecision` | anchored | handle_provider_failure_with_response_code_and_active_keys<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_runtime_shared.rs</small> | run_v3_relay_provider_failure_policy_with_response_source_and_active_keys<br/><small>routecodex-v3-runtime/src/provider_failure_runtime_policy.rs</small> | `v3.provider_action_gate` |
| `v3-provider-action-gate-16` | `V3Error01SourceRaised` → `V3Error05ExecutionDecision` | anchored | handle_provider_failure_with_response_code_and_active_keys<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_runtime_shared.rs</small> | run_v3_relay_provider_failure_policy_with_response_source_and_active_keys<br/><small>routecodex-v3-runtime/src/provider_failure_runtime_policy.rs</small> | `v3.provider_action_gate` |
| `v3-provider-action-gate-33` | `V3ProviderRespInbound01Raw` → `V3ProviderActionSuccessObserved` | anchored | execute_v3_direct_runtime_kernel_core_resident<br/><small>routecodex-v3-runtime/src/kernel/v3_direct_core.rs</small> | V3UnifiedAttemptSkeleton::settle_attempt_success_full<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/unified_attempt.rs</small> | `v3.provider_action_gate` |
| `v3-provider-action-gate-34` | `V3ProviderActionSuccessObserved` → `V3ProviderActionSuccessRecorded` | anchored | V3UnifiedAttemptSkeleton::settle_attempt_success_full<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/unified_attempt.rs</small> | V3UnifiedAttemptSkeleton::settle_success<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/unified_attempt.rs</small> | `v3.provider_action_gate` |
| `v3-provider-action-gate-36` | `V3ProviderActionFailureObserved` → `V3ProviderActionFailureRecorded` | anchored | run_v3_direct_provider_failure_policy_inner<br/><small>routecodex-v3-runtime/src/kernel/direct_runtime_helpers.rs</small> | settle_v3_direct_health_and_successors<br/><small>routecodex-v3-runtime/src/provider_failure_runtime_policy.rs</small> | `v3.provider_action_gate` |
| `v3-provider-action-gate-37` | `V3ProviderRespInbound01Raw` → `V3ProviderActionSuccessObserved` | anchored | execute_v3_relay_runtime_core_resident<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_runtime_core.rs</small> | V3UnifiedAttemptSkeleton::settle_attempt_success_full<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/unified_attempt.rs</small> | `v3.provider_action_gate` |
| `v3-provider-action-gate-38` | `V3ProviderActionSuccessObserved` → `V3ProviderActionSuccessRecorded` | anchored | V3UnifiedAttemptSkeleton::settle_success<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/unified_attempt.rs</small> | V3ProviderFailureRuntimeHealth::record_provider_success_with_business_recovery<br/><small>routecodex-v3-runtime/src/provider_failure_runtime_policy/health.rs</small> | `v3.provider_action_gate` |
| `v3-provider-action-gate-46` | `V3AnthropicRelayRuntime` → `V3RelayCore` | anchored | execute_v3_anthropic_relay_runtime_inner_with_refill<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/anthropic/anthropic_relay_runtime.rs</small> | execute_v3_relay_runtime_with_chat_process_refill_and_options<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_runtime_core.rs</small> | `v3.provider_action_gate` |
| `v3-provider-action-gate-48` | `V3ProviderRespInbound01Raw` → `V3ProviderResponsesEventCodec` | anchored | record_direct_sse_provider_event_json_chunk<br/><small>routecodex-v3-runtime/src/kernel/direct_runtime_helpers_stream.rs</small> | classify_v3_provider_sse_json_data<br/><small>routecodex-v3-runtime/src/hub_v1/sse_trees/provider_sse_json_codec.rs</small> | `v3.provider_action_gate` |
| `v3-provider-action-gate-49` | `V3ProviderResponsesEventCodec` → `V3ProviderResponsesTerminalOrFailureObserved` | anchored | record_direct_sse_provider_event_json_chunk<br/><small>routecodex-v3-runtime/src/kernel/direct_runtime_helpers_stream.rs</small> | project_frame<br/><small>routecodex-v3-runtime/src/hub_v1/sse_trees/stream_transducer.rs</small> | `v3.provider_action_gate` |
| `v3-provider-action-gate-50` | `V3ProviderRespInbound01Raw` → `V3ProviderResponsesEventCodec` | anchored | build_v3_hub_resp_inbound_02_from_responses_provider_stream_events<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_relay_runtime/provider_stream_materialization.rs</small> | observe_v3_runtime_responses_sse_semantic_frame_typed<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_relay_runtime/responses_provider_event_codec.rs</small> | `v3.provider_action_gate` |
| `v3-provider-action-gate-51` | `V3ProviderResponsesEventCodec` → `V3ProviderResponsesTerminalOrFailureObserved` | anchored | apply_v3_typed_responses_event<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_relay_runtime/responses_provider_event_codec.rs</small> | V3ResponsesSseReducerState::apply_event<br/><small>routecodex-v3-protocols/src/sse_trees/responses_sse_tree.rs</small> | `v3.provider_action_gate` |

## v3.build_test_artifact_budget

Canonical V3 Cargo tests emit test-owned artifacts, release them on every terminal outcome, retain reusable dependencies within budget, and fail explicitly above 2 GiB.

Owner feature: `v3.build_test_artifact_budget`
Manifest: `docs/architecture/manifests/v3.build_test_artifact_budget.mainline.yml`

```mermaid
flowchart TD
  subgraph c_67_v3_build_test_artifact_budget_m_v3_scripts["v3/scripts"]
    c_67_v3_build_test_artifact_budget_0["v3/scripts<br/>runV3CargoTest<br/><small>v3/scripts/run-v3-cargo-test.mjs</small>"]
    c_67_v3_build_test_artifact_budget_1["v3/scripts<br/>executeCargo<br/><small>v3/scripts/run-v3-cargo-test.mjs</small>"]
    c_67_v3_build_test_artifact_budget_2["v3/scripts<br/>releaseOwnedTestArtifacts<br/><small>v3/scripts/run-v3-cargo-test.mjs</small>"]
    c_67_v3_build_test_artifact_budget_3["v3/scripts<br/>verifyV3DebugBudget<br/><small>v3/scripts/run-v3-cargo-test.mjs</small>"]
  end
  c_67_v3_build_test_artifact_budget_0 -->|v3-build-test-budget-01<br/>V3BuildTest01CommandAccepted → V3BuildTest02ArtifactsProduced| c_67_v3_build_test_artifact_budget_1
  c_67_v3_build_test_artifact_budget_0 -->|v3-build-test-budget-02<br/>V3BuildTest02ArtifactsProduced → V3BuildTest03OwnedArtifactsReleased| c_67_v3_build_test_artifact_budget_2
  c_67_v3_build_test_artifact_budget_0 -->|v3-build-test-budget-03<br/>V3BuildTest03OwnedArtifactsReleased → V3BuildTest04BudgetVerified| c_67_v3_build_test_artifact_budget_3
```

| Step | Node edge | Status | Caller | Callee | Owner |
| --- | --- | --- | --- | --- | --- |
| `v3-build-test-budget-01` | `V3BuildTest01CommandAccepted` → `V3BuildTest02ArtifactsProduced` | anchored | runV3CargoTest<br/><small>v3/scripts/run-v3-cargo-test.mjs</small> | executeCargo<br/><small>v3/scripts/run-v3-cargo-test.mjs</small> | `v3.build_test_artifact_budget` |
| `v3-build-test-budget-02` | `V3BuildTest02ArtifactsProduced` → `V3BuildTest03OwnedArtifactsReleased` | anchored | runV3CargoTest<br/><small>v3/scripts/run-v3-cargo-test.mjs</small> | releaseOwnedTestArtifacts<br/><small>v3/scripts/run-v3-cargo-test.mjs</small> | `v3.build_test_artifact_budget` |
| `v3-build-test-budget-03` | `V3BuildTest03OwnedArtifactsReleased` → `V3BuildTest04BudgetVerified` | anchored | runV3CargoTest<br/><small>v3/scripts/run-v3-cargo-test.mjs</small> | verifyV3DebugBudget<br/><small>v3/scripts/run-v3-cargo-test.mjs</small> | `v3.build_test_artifact_budget` |

## v3.route_classifier.facts_classification

Route facts classification stays local to the route-classifier crate; Virtual Router and runtime request-facts builders consume classification decisions, never payload patches.

Owner feature: `v3.route_classifier_local_owner`

```mermaid
flowchart TD
  subgraph c_68_v3_route_classifier_facts_classification_m_routecodex_v3_route_classifier["routecodex-v3-route-classifier"]
    c_68_v3_route_classifier_facts_classification_1["routecodex-v3-route-classifier<br/>classify_route<br/><small>routecodex-v3-route-classifier/src/route.rs</small>"]
  end
  subgraph c_68_v3_route_classifier_facts_classification_m_v3_runtime["v3-runtime"]
    c_68_v3_route_classifier_facts_classification_0["v3-runtime<br/>build_v3_router_request_facts_for_entry_with_control<br/><small>routecodex-v3-runtime/src/nodes.rs</small>"]
  end
  c_68_v3_route_classifier_facts_classification_0 -->|v3-route-classifier-facts-01<br/>V3RouterRequestFacts → V3RouteClassification| c_68_v3_route_classifier_facts_classification_1
```

| Step | Node edge | Status | Caller | Callee | Owner |
| --- | --- | --- | --- | --- | --- |
| `v3-route-classifier-facts-01` | `V3RouterRequestFacts` → `V3RouteClassification` | anchored | build_v3_router_request_facts_for_entry_with_control<br/><small>routecodex-v3-runtime/src/nodes.rs</small> | classify_route<br/><small>routecodex-v3-route-classifier/src/route.rs</small> | `v3.route_classifier_local_owner` |

## v3.sse.protocol_codec_projection_boundary

Opaque SSE framing feeds adjacent provider/client protocol codecs; runtime and server do not infer semantic terminality or control state.

Owner feature: `v3.sse_protocol_codec_projection_boundary`
Manifest: `docs/architecture/manifests/v3.sse.protocol_codec_projection.mainline.yml`

```mermaid
flowchart TD
  subgraph c_69_v3_sse_protocol_codec_projection_boundary_m_routecodex_v3_sse["routecodex-v3-sse"]
    c_69_v3_sse_protocol_codec_projection_boundary_1["routecodex-v3-sse<br/>SseIncrementalDecoder::push<br/><small>routecodex-v3-sse/src/lib.rs</small>"]
  end
  subgraph c_69_v3_sse_protocol_codec_projection_boundary_m_v3_runtime__hub_v1["v3-runtime::hub_v1"]
    c_69_v3_sse_protocol_codec_projection_boundary_0["v3-runtime::hub_v1<br/>project_sse_stream<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/openai_chat/openai_chat_relay_runtime.rs</small>"]
    c_69_v3_sse_protocol_codec_projection_boundary_2["v3-runtime::hub_v1<br/>project_sse_event_payload<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/openai_chat/openai_chat_relay_runtime_sse.rs</small>"]
    c_69_v3_sse_protocol_codec_projection_boundary_3["v3-runtime::hub_v1<br/>build_v3_hub_resp_inbound_02_from_provider_resp_compat_02<br/><small>routecodex-v3-runtime/src/hub_v1/resp_inbound_02_normalized.rs</small>"]
    c_69_v3_sse_protocol_codec_projection_boundary_4["v3-runtime::hub_v1<br/>enqueue_sse_client_chunks<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/openai_chat/openai_chat_relay_runtime.rs</small>"]
  end
  c_69_v3_sse_protocol_codec_projection_boundary_0 -->|v3-sse-codec-01<br/>V3ProviderRespInbound01Raw → V3SseTransportIn03ValidatedFrameStream| c_69_v3_sse_protocol_codec_projection_boundary_1
  c_69_v3_sse_protocol_codec_projection_boundary_2 -->|v3-sse-codec-02<br/>V3SseTransportIn03ValidatedFrameStream → V3HubRespInbound02Normalized| c_69_v3_sse_protocol_codec_projection_boundary_3
  c_69_v3_sse_protocol_codec_projection_boundary_0 -->|v3-sse-codec-03<br/>V3HubRespChatProcess03Governed → V3HubRespOutbound05ClientSemantic| c_69_v3_sse_protocol_codec_projection_boundary_4
```

| Step | Node edge | Status | Caller | Callee | Owner |
| --- | --- | --- | --- | --- | --- |
| `v3-sse-codec-01` | `V3ProviderRespInbound01Raw` → `V3SseTransportIn03ValidatedFrameStream` | anchored | project_sse_stream<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/openai_chat/openai_chat_relay_runtime.rs</small> | SseIncrementalDecoder::push<br/><small>routecodex-v3-sse/src/lib.rs</small> | `v3.sse_protocol_codec_projection_boundary` |
| `v3-sse-codec-02` | `V3SseTransportIn03ValidatedFrameStream` → `V3HubRespInbound02Normalized` | anchored | project_sse_event_payload<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/openai_chat/openai_chat_relay_runtime_sse.rs</small> | build_v3_hub_resp_inbound_02_from_provider_resp_compat_02<br/><small>routecodex-v3-runtime/src/hub_v1/resp_inbound_02_normalized.rs</small> | `v3.sse_protocol_codec_projection_boundary` |
| `v3-sse-codec-03` | `V3HubRespChatProcess03Governed` → `V3HubRespOutbound05ClientSemantic` | anchored | project_sse_stream<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/openai_chat/openai_chat_relay_runtime.rs</small> | enqueue_sse_client_chunks<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/openai_chat/openai_chat_relay_runtime.rs</small> | `v3.sse_protocol_codec_projection_boundary` |

## vr.current_turn_typed_route_facts

Typed current-turn route facts, including the latest Responses tool batch, are produced before VR selection and cannot be reconstructed from request history or business text. Images, tools, search calls and their results only classify when they belong structurally to the current turn; earlier user/tool turns remain business history and never change the current classification.

Owner feature: `vr.current_turn_typed_route_facts`

```mermaid
flowchart TD
  subgraph c_70_vr_current_turn_typed_route_facts_m_routecodex_v3_route_classifier["routecodex-v3-route-classifier"]
    c_70_vr_current_turn_typed_route_facts_1["routecodex-v3-route-classifier<br/>build_v3_current_turn_route_facts<br/><small>routecodex-v3-route-classifier/src/active_turn.rs</small>"]
    c_70_vr_current_turn_typed_route_facts_2["routecodex-v3-route-classifier<br/>classify_route<br/><small>routecodex-v3-route-classifier/src/route.rs</small>"]
  end
  subgraph c_70_vr_current_turn_typed_route_facts_m_v3_runtime["v3-runtime"]
    c_70_vr_current_turn_typed_route_facts_0["v3-runtime<br/>build_v3_router_request_facts_for_entry_with_control<br/><small>routecodex-v3-runtime/src/nodes.rs</small>"]
  end
  c_70_vr_current_turn_typed_route_facts_0 -->|v3-route-classifier-facts-02<br/>V3HubReqInbound02Normalized → V3CurrentTurnRouteFacts| c_70_vr_current_turn_typed_route_facts_1
  c_70_vr_current_turn_typed_route_facts_0 -->|vr-current-turn-01<br/>V3CurrentTurnRouteFacts → V3RouterRequestFacts| c_70_vr_current_turn_typed_route_facts_2
```

| Step | Node edge | Status | Caller | Callee | Owner |
| --- | --- | --- | --- | --- | --- |
| `v3-route-classifier-facts-02` | `V3HubReqInbound02Normalized` → `V3CurrentTurnRouteFacts` | anchored | build_v3_router_request_facts_for_entry_with_control<br/><small>routecodex-v3-runtime/src/nodes.rs</small> | build_v3_current_turn_route_facts<br/><small>routecodex-v3-route-classifier/src/active_turn.rs</small> | `v3.route_classifier_local_owner` |
| `vr-current-turn-01` | `V3CurrentTurnRouteFacts` → `V3RouterRequestFacts` | anchored | build_v3_router_request_facts_for_entry_with_control<br/><small>routecodex-v3-runtime/src/nodes.rs</small> | classify_route<br/><small>routecodex-v3-route-classifier/src/route.rs</small> | `vr.current_turn_typed_route_facts` |

## v3.provider_declared_successor_selection

Direct and Relay use one pre-transport selection boundary that immediately scans captured declared successors and never waits on capacity, probes, cooldown recovery, or Router reentry.

Owner feature: `v3.provider_global_subscription_probe`

```mermaid
flowchart TD
  subgraph c_71_v3_provider_declared_successor_selection_m_v3_runtime["v3-runtime"]
    c_71_v3_provider_declared_successor_selection_0["v3-runtime<br/>execute_v3_direct_runtime_kernel_core_resident<br/><small>routecodex-v3-runtime/src/kernel/v3_direct_core.rs</small>"]
    c_71_v3_provider_declared_successor_selection_1["v3-runtime<br/>run_v3_plan_execution_operator_with_probes<br/><small>routecodex-v3-runtime/src/operation_runner/plan_execution.rs</small>"]
    c_71_v3_provider_declared_successor_selection_2["v3-runtime<br/>execute_v3_responses_direct_runtime_kernel_core_resident<br/><small>routecodex-v3-runtime/src/kernel.rs</small>"]
  end
  subgraph c_71_v3_provider_declared_successor_selection_m_v3_runtime__hub_v1["v3-runtime::hub_v1"]
    c_71_v3_provider_declared_successor_selection_3["v3-runtime::hub_v1<br/>execute_v3_relay_runtime_core<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_runtime_core.rs</small>"]
    c_71_v3_provider_declared_successor_selection_4["v3-runtime::hub_v1<br/>execute_v3_responses_relay_runtime_inner<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_relay_runtime_inner.rs</small>"]
  end
  c_71_v3_provider_declared_successor_selection_0 -->|v3-rd-target-select-direct-successor-scan<br/>V3Target09CandidateSetExpanded → V3Target10ConcreteProviderSelected| c_71_v3_provider_declared_successor_selection_1
  c_71_v3_provider_declared_successor_selection_2 -->|v3-rd-target-select-responses-direct-successor-scan<br/>V3Target09CandidateSetExpanded → V3Target10ConcreteProviderSelected| c_71_v3_provider_declared_successor_selection_1
  c_71_v3_provider_declared_successor_selection_3 -->|v3-rd-target-select-relay-core-successor-scan<br/>V3Target09CandidateSetExpanded → V3Target10ConcreteProviderSelected| c_71_v3_provider_declared_successor_selection_1
  c_71_v3_provider_declared_successor_selection_4 -->|v3-rd-target-select-responses-relay-successor-scan<br/>V3Target09CandidateSetExpanded → V3Target10ConcreteProviderSelected| c_71_v3_provider_declared_successor_selection_1
  c_71_v3_provider_declared_successor_selection_3 -->|v3-rd-target-select-anthropic-relay-successor-scan<br/>V3Target09CandidateSetExpanded → V3Target10ConcreteProviderSelected| c_71_v3_provider_declared_successor_selection_1
```

| Step | Node edge | Status | Caller | Callee | Owner |
| --- | --- | --- | --- | --- | --- |
| `v3-rd-target-select-direct-successor-scan` | `V3Target09CandidateSetExpanded` → `V3Target10ConcreteProviderSelected` | anchored | execute_v3_direct_runtime_kernel_core_resident<br/><small>routecodex-v3-runtime/src/kernel/v3_direct_core.rs</small> | run_v3_plan_execution_operator_with_probes<br/><small>routecodex-v3-runtime/src/operation_runner/plan_execution.rs</small> | `v3.provider_global_subscription_probe` |
| `v3-rd-target-select-responses-direct-successor-scan` | `V3Target09CandidateSetExpanded` → `V3Target10ConcreteProviderSelected` | anchored | execute_v3_responses_direct_runtime_kernel_core_resident<br/><small>routecodex-v3-runtime/src/kernel.rs</small> | run_v3_plan_execution_operator_with_probes<br/><small>routecodex-v3-runtime/src/operation_runner/plan_execution.rs</small> | `v3.provider_global_subscription_probe` |
| `v3-rd-target-select-relay-core-successor-scan` | `V3Target09CandidateSetExpanded` → `V3Target10ConcreteProviderSelected` | anchored | execute_v3_relay_runtime_core<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_runtime_core.rs</small> | run_v3_plan_execution_operator_with_probes<br/><small>routecodex-v3-runtime/src/operation_runner/plan_execution.rs</small> | `v3.provider_global_subscription_probe` |
| `v3-rd-target-select-responses-relay-successor-scan` | `V3Target09CandidateSetExpanded` → `V3Target10ConcreteProviderSelected` | anchored | execute_v3_responses_relay_runtime_inner<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_relay_runtime_inner.rs</small> | run_v3_plan_execution_operator_with_probes<br/><small>routecodex-v3-runtime/src/operation_runner/plan_execution.rs</small> | `v3.provider_global_subscription_probe` |
| `v3-rd-target-select-anthropic-relay-successor-scan` | `V3Target09CandidateSetExpanded` → `V3Target10ConcreteProviderSelected` | anchored | execute_v3_relay_runtime_core<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_runtime_core.rs</small> | run_v3_plan_execution_operator_with_probes<br/><small>routecodex-v3-runtime/src/operation_runner/plan_execution.rs</small> | `v3.provider_global_subscription_probe` |

## v3.provider_global_subscription_probe

A reversible Server aggregate owner supervises fair bounded Runtime probe scheduling; rollback resumes normal due filtering, terminal exit joins owned work, and HTTP 2xx restores only the exact Provider identity.

Owner feature: `v3.provider_global_subscription_probe`
Manifest: `docs/architecture/manifests/v3.provider_global_subscription_probe.mainline.yml`

```mermaid
flowchart TD
  subgraph c_72_v3_provider_global_subscription_probe_m_v3_error["v3-error"]
    c_72_v3_provider_global_subscription_probe_27["v3-error<br/>build_v3_error_02_classified_from_v3_error_01_with_provider_global_policy<br/><small>routecodex-v3-error/src/lib.rs</small>"]
  end
  subgraph c_72_v3_provider_global_subscription_probe_m_v3_provider_responses["v3-provider-responses"]
    c_72_v3_provider_global_subscription_probe_1["v3-provider-responses<br/>V3ProviderHealthStore::acquire_provider_cooldown_probe<br/><small>routecodex-v3-provider-responses/src/health.rs</small>"]
    c_72_v3_provider_global_subscription_probe_10["v3-provider-responses<br/>V3ProviderHealthStore::provider_cooldown_probe_keys_with_interface<br/><small>routecodex-v3-provider-responses/src/health/probe_schedule.rs</small>"]
    c_72_v3_provider_global_subscription_probe_13["v3-provider-responses<br/>ProviderResponsesTransport::send_probe<br/><small>routecodex-v3-provider-responses/src/transport/probe.rs</small>"]
    c_72_v3_provider_global_subscription_probe_15["v3-provider-responses<br/>V3ProviderHealthStore::complete_provider_cooldown_probe_success_if_current_with_permit<br/><small>routecodex-v3-provider-responses/src/health.rs</small>"]
    c_72_v3_provider_global_subscription_probe_17["v3-provider-responses<br/>V3ProviderHealthStore::record_provider_failure_action_for_interface<br/><small>routecodex-v3-provider-responses/src/health.rs</small>"]
    c_72_v3_provider_global_subscription_probe_18["v3-provider-responses<br/>V3ProviderHealthStore::record_provider_failure_action_if_cooled_for_interface<br/><small>routecodex-v3-provider-responses/src/health.rs</small>"]
    c_72_v3_provider_global_subscription_probe_19["v3-provider-responses<br/>V3ProviderHealthStore::complete_provider_cooldown_probe_failure_with_permit<br/><small>routecodex-v3-provider-responses/src/health.rs</small>"]
    c_72_v3_provider_global_subscription_probe_21["v3-provider-responses<br/>V3ProviderHealthStore::cancel_provider_cooldown_probe<br/><small>routecodex-v3-provider-responses/src/health/probe_schedule.rs</small>"]
    c_72_v3_provider_global_subscription_probe_23["v3-provider-responses<br/>V3ProviderHealthStore::complete_provider_cooldown_probe_success_with_permit<br/><small>routecodex-v3-provider-responses/src/health.rs</small>"]
  end
  subgraph c_72_v3_provider_global_subscription_probe_m_v3_runtime["v3-runtime"]
    c_72_v3_provider_global_subscription_probe_0["v3-runtime<br/>V3ProviderFailureRuntimeHealth::run_due_provider_health_probes<br/><small>routecodex-v3-runtime/src/provider_failure_runtime_policy.rs</small>"]
    c_72_v3_provider_global_subscription_probe_4["v3-runtime<br/>V3ProviderFailureRuntimeHealth::aggregate_provider_probe_lifecycle<br/><small>routecodex-v3-runtime/src/provider_failure_runtime_policy/probe_lifecycle.rs</small>"]
    c_72_v3_provider_global_subscription_probe_6["v3-runtime<br/>V3ProviderFailureRuntimeHealth::aggregate_provider_probe_lifecycle_resume<br/><small>routecodex-v3-runtime/src/provider_failure_runtime_policy/probe_lifecycle.rs</small>"]
    c_72_v3_provider_global_subscription_probe_9["v3-runtime<br/>V3ProviderFailureRuntimeHealth::aggregate_provider_probe_scheduler<br/><small>routecodex-v3-runtime/src/provider_failure_runtime_policy/probe_lifecycle.rs</small>"]
    c_72_v3_provider_global_subscription_probe_11["v3-runtime<br/>probe_v3_provider_global_target<br/><small>routecodex-v3-runtime/src/provider_failure_runtime_policy.rs</small>"]
    c_72_v3_provider_global_subscription_probe_12["v3-runtime<br/>probe_v3_provider_global_target_impl<br/><small>routecodex-v3-runtime/src/provider_failure_global_probe.rs</small>"]
    c_72_v3_provider_global_subscription_probe_14["v3-runtime<br/>complete_v3_provider_health_probe<br/><small>routecodex-v3-runtime/src/provider_failure_runtime_policy/probe_lifecycle.rs</small>"]
    c_72_v3_provider_global_subscription_probe_16["v3-runtime<br/>V3ProviderFailureRuntimeHealth::defer_provider_health_action<br/><small>routecodex-v3-runtime/src/provider_failure_runtime_policy/precool_hold.rs</small>"]
    c_72_v3_provider_global_subscription_probe_20["v3-runtime<br/>V3ProviderProbeCancellationGuard::drop<br/><small>routecodex-v3-runtime/src/provider_failure_runtime_policy.rs</small>"]
    c_72_v3_provider_global_subscription_probe_22["v3-runtime<br/>V3ProviderFailureRuntimeHealth::run_cooldown_rescue_probes_for_candidates<br/><small>routecodex-v3-runtime/src/provider_failure_runtime_policy/cooldown_rescue.rs</small>"]
    c_72_v3_provider_global_subscription_probe_26["v3-runtime<br/>V3ProviderFailureRuntimeHealth::record_provider_global_health_for_classified_error<br/><small>routecodex-v3-runtime/src/provider_failure_global_probe.rs</small>"]
  end
  subgraph c_72_v3_provider_global_subscription_probe_m_v3_runtime__hub_v1["v3-runtime::hub_v1"]
    c_72_v3_provider_global_subscription_probe_25["v3-runtime::hub_v1<br/>execute_v3_responses_relay_runtime_inner<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_relay_runtime_inner.rs</small>"]
  end
  subgraph c_72_v3_provider_global_subscription_probe_m_v3_server["v3-server"]
    c_72_v3_provider_global_subscription_probe_2["v3-server<br/>spawn_v3_server_aggregate_with_admin_and_hooks_sidecar_socket<br/><small>routecodex-v3-server/src/lib.rs</small>"]
    c_72_v3_provider_global_subscription_probe_3["v3-server<br/>AggregateProbeLifecycle::start<br/><small>routecodex-v3-server/src/aggregate_probe_lifecycle.rs</small>"]
    c_72_v3_provider_global_subscription_probe_5["v3-server<br/>AggregateProbeLifecycle::supervise<br/><small>routecodex-v3-server/src/aggregate_probe_lifecycle.rs</small>"]
    c_72_v3_provider_global_subscription_probe_7["v3-server<br/>V3ServerAggregateHandle::prepare_exec_attempt<br/><small>routecodex-v3-server/src/lib.rs</small>"]
    c_72_v3_provider_global_subscription_probe_8["v3-server<br/>AggregateProbeLifecycle::quiesce<br/><small>routecodex-v3-server/src/aggregate_probe_lifecycle.rs</small>"]
    c_72_v3_provider_global_subscription_probe_24["v3-server<br/>spawn_v3_server_aggregate<br/><small>routecodex-v3-server/src/lib.rs</small>"]
  end
  c_72_v3_provider_global_subscription_probe_0 -->|v3-provider-global-probe-01<br/>V3ProviderHealthStore → V3ProviderHealthProbePermit| c_72_v3_provider_global_subscription_probe_1
  c_72_v3_provider_global_subscription_probe_2 -->|v3-provider-global-probe-02-owner<br/>V3ServerAggregateLifecycle → V3ServerProbeOwner| c_72_v3_provider_global_subscription_probe_3
  c_72_v3_provider_global_subscription_probe_3 -->|v3-provider-global-probe-02<br/>V3ServerProbeOwner → V3ProviderGlobalProbeExecution| c_72_v3_provider_global_subscription_probe_4
  c_72_v3_provider_global_subscription_probe_5 -->|v3-provider-global-probe-02-resume<br/>V3ServerProbeOwner → V3ProviderGlobalProbeExecution| c_72_v3_provider_global_subscription_probe_6
  c_72_v3_provider_global_subscription_probe_7 -->|v3-provider-global-probe-02-quiesce<br/>V3ServerAggregateLifecycle → V3ServerProbeOwner| c_72_v3_provider_global_subscription_probe_8
  c_72_v3_provider_global_subscription_probe_9 -->|v3-provider-global-probe-02-schedule<br/>V3ProviderGlobalProbeExecution → V3ProviderHealthStore| c_72_v3_provider_global_subscription_probe_10
  c_72_v3_provider_global_subscription_probe_0 -->|v3-provider-global-probe-02-target<br/>V3ProviderHealthProbePermit → V3ProviderGlobalProbeExecution| c_72_v3_provider_global_subscription_probe_11
  c_72_v3_provider_global_subscription_probe_12 -->|v3-provider-global-probe-http-status<br/>V3ProviderGlobalProbeExecution → V3ProviderProbeHttpStatus| c_72_v3_provider_global_subscription_probe_13
  c_72_v3_provider_global_subscription_probe_14 -->|v3-provider-global-probe-02-success<br/>V3ProviderGlobalProbeExecution → V3ProviderHealthStore| c_72_v3_provider_global_subscription_probe_15
  c_72_v3_provider_global_subscription_probe_16 -->|v3-provider-real-http-failure-observed<br/>V3Error03TargetLocalAction → V3ProviderHealthStore| c_72_v3_provider_global_subscription_probe_17
  c_72_v3_provider_global_subscription_probe_16 -->|v3-provider-precool-join-existing-cooldown<br/>V3ProviderGlobalProbeExecution → V3ProviderHealthStore| c_72_v3_provider_global_subscription_probe_18
  c_72_v3_provider_global_subscription_probe_14 -->|v3-provider-global-probe-02-failure<br/>V3ProviderGlobalProbeExecution → V3ProviderHealthStore| c_72_v3_provider_global_subscription_probe_19
  c_72_v3_provider_global_subscription_probe_20 -->|v3-provider-global-probe-owner-cancel<br/>V3ProviderProbeCancellationGuard → V3ProviderHealthStore| c_72_v3_provider_global_subscription_probe_21
  c_72_v3_provider_global_subscription_probe_22 -->|v3-provider-global-probe-inline-rescue-success<br/>V3ProviderGlobalProbeExecution → V3ProviderHealthStore| c_72_v3_provider_global_subscription_probe_23
  c_72_v3_provider_global_subscription_probe_22 -->|v3-provider-global-probe-inline-rescue-failure<br/>V3ProviderGlobalProbeExecution → V3ProviderHealthStore| c_72_v3_provider_global_subscription_probe_19
  c_72_v3_provider_global_subscription_probe_24 -->|v3-provider-global-probe-02-persistent<br/>V3ServerAggregateLifecycle → V3ProviderGlobalProbeExecution| c_72_v3_provider_global_subscription_probe_0
  c_72_v3_provider_global_subscription_probe_25 -->|v3-provider-global-probe-03<br/>V3Error02Classified → V3ProviderHealthStore| c_72_v3_provider_global_subscription_probe_26
  c_72_v3_provider_global_subscription_probe_25 -->|v3-provider-global-probe-error-classification<br/>V3Error01SourceRaised → V3Error02Classified| c_72_v3_provider_global_subscription_probe_27
```

| Step | Node edge | Status | Caller | Callee | Owner |
| --- | --- | --- | --- | --- | --- |
| `v3-provider-global-probe-01` | `V3ProviderHealthStore` → `V3ProviderHealthProbePermit` | anchored | V3ProviderFailureRuntimeHealth::run_due_provider_health_probes<br/><small>routecodex-v3-runtime/src/provider_failure_runtime_policy.rs</small> | V3ProviderHealthStore::acquire_provider_cooldown_probe<br/><small>routecodex-v3-provider-responses/src/health.rs</small> | `v3.provider_global_subscription_probe` |
| `v3-provider-global-probe-02-owner` | `V3ServerAggregateLifecycle` → `V3ServerProbeOwner` | anchored | spawn_v3_server_aggregate_with_admin_and_hooks_sidecar_socket<br/><small>routecodex-v3-server/src/lib.rs</small> | AggregateProbeLifecycle::start<br/><small>routecodex-v3-server/src/aggregate_probe_lifecycle.rs</small> | `v3.provider_global_subscription_probe` |
| `v3-provider-global-probe-02` | `V3ServerProbeOwner` → `V3ProviderGlobalProbeExecution` | anchored | AggregateProbeLifecycle::start<br/><small>routecodex-v3-server/src/aggregate_probe_lifecycle.rs</small> | V3ProviderFailureRuntimeHealth::aggregate_provider_probe_lifecycle<br/><small>routecodex-v3-runtime/src/provider_failure_runtime_policy/probe_lifecycle.rs</small> | `v3.provider_global_subscription_probe` |
| `v3-provider-global-probe-02-resume` | `V3ServerProbeOwner` → `V3ProviderGlobalProbeExecution` | anchored | AggregateProbeLifecycle::supervise<br/><small>routecodex-v3-server/src/aggregate_probe_lifecycle.rs</small> | V3ProviderFailureRuntimeHealth::aggregate_provider_probe_lifecycle_resume<br/><small>routecodex-v3-runtime/src/provider_failure_runtime_policy/probe_lifecycle.rs</small> | `v3.provider_global_subscription_probe` |
| `v3-provider-global-probe-02-quiesce` | `V3ServerAggregateLifecycle` → `V3ServerProbeOwner` | anchored | V3ServerAggregateHandle::prepare_exec_attempt<br/><small>routecodex-v3-server/src/lib.rs</small> | AggregateProbeLifecycle::quiesce<br/><small>routecodex-v3-server/src/aggregate_probe_lifecycle.rs</small> | `v3.provider_global_subscription_probe` |
| `v3-provider-global-probe-02-schedule` | `V3ProviderGlobalProbeExecution` → `V3ProviderHealthStore` | anchored | V3ProviderFailureRuntimeHealth::aggregate_provider_probe_scheduler<br/><small>routecodex-v3-runtime/src/provider_failure_runtime_policy/probe_lifecycle.rs</small> | V3ProviderHealthStore::provider_cooldown_probe_keys_with_interface<br/><small>routecodex-v3-provider-responses/src/health/probe_schedule.rs</small> | `v3.provider_global_subscription_probe` |
| `v3-provider-global-probe-02-target` | `V3ProviderHealthProbePermit` → `V3ProviderGlobalProbeExecution` | anchored | V3ProviderFailureRuntimeHealth::run_due_provider_health_probes<br/><small>routecodex-v3-runtime/src/provider_failure_runtime_policy.rs</small> | probe_v3_provider_global_target<br/><small>routecodex-v3-runtime/src/provider_failure_runtime_policy.rs</small> | `v3.provider_global_subscription_probe` |
| `v3-provider-global-probe-http-status` | `V3ProviderGlobalProbeExecution` → `V3ProviderProbeHttpStatus` | anchored | probe_v3_provider_global_target_impl<br/><small>routecodex-v3-runtime/src/provider_failure_global_probe.rs</small> | ProviderResponsesTransport::send_probe<br/><small>routecodex-v3-provider-responses/src/transport/probe.rs</small> | `v3.provider_global_subscription_probe` |
| `v3-provider-global-probe-02-success` | `V3ProviderGlobalProbeExecution` → `V3ProviderHealthStore` | anchored | complete_v3_provider_health_probe<br/><small>routecodex-v3-runtime/src/provider_failure_runtime_policy/probe_lifecycle.rs</small> | V3ProviderHealthStore::complete_provider_cooldown_probe_success_if_current_with_permit<br/><small>routecodex-v3-provider-responses/src/health.rs</small> | `v3.provider_global_subscription_probe` |
| `v3-provider-real-http-failure-observed` | `V3Error03TargetLocalAction` → `V3ProviderHealthStore` | anchored | V3ProviderFailureRuntimeHealth::defer_provider_health_action<br/><small>routecodex-v3-runtime/src/provider_failure_runtime_policy/precool_hold.rs</small> | V3ProviderHealthStore::record_provider_failure_action_for_interface<br/><small>routecodex-v3-provider-responses/src/health.rs</small> | `v3.provider_global_subscription_probe` |
| `v3-provider-precool-join-existing-cooldown` | `V3ProviderGlobalProbeExecution` → `V3ProviderHealthStore` | anchored | V3ProviderFailureRuntimeHealth::defer_provider_health_action<br/><small>routecodex-v3-runtime/src/provider_failure_runtime_policy/precool_hold.rs</small> | V3ProviderHealthStore::record_provider_failure_action_if_cooled_for_interface<br/><small>routecodex-v3-provider-responses/src/health.rs</small> | `v3.provider_global_subscription_probe` |
| `v3-provider-global-probe-02-failure` | `V3ProviderGlobalProbeExecution` → `V3ProviderHealthStore` | anchored | complete_v3_provider_health_probe<br/><small>routecodex-v3-runtime/src/provider_failure_runtime_policy/probe_lifecycle.rs</small> | V3ProviderHealthStore::complete_provider_cooldown_probe_failure_with_permit<br/><small>routecodex-v3-provider-responses/src/health.rs</small> | `v3.provider_global_subscription_probe` |
| `v3-provider-global-probe-owner-cancel` | `V3ProviderProbeCancellationGuard` → `V3ProviderHealthStore` | anchored | V3ProviderProbeCancellationGuard::drop<br/><small>routecodex-v3-runtime/src/provider_failure_runtime_policy.rs</small> | V3ProviderHealthStore::cancel_provider_cooldown_probe<br/><small>routecodex-v3-provider-responses/src/health/probe_schedule.rs</small> | `v3.provider_global_subscription_probe` |
| `v3-provider-global-probe-inline-rescue-success` | `V3ProviderGlobalProbeExecution` → `V3ProviderHealthStore` | anchored | V3ProviderFailureRuntimeHealth::run_cooldown_rescue_probes_for_candidates<br/><small>routecodex-v3-runtime/src/provider_failure_runtime_policy/cooldown_rescue.rs</small> | V3ProviderHealthStore::complete_provider_cooldown_probe_success_with_permit<br/><small>routecodex-v3-provider-responses/src/health.rs</small> | `v3.provider_global_subscription_probe` |
| `v3-provider-global-probe-inline-rescue-failure` | `V3ProviderGlobalProbeExecution` → `V3ProviderHealthStore` | anchored | V3ProviderFailureRuntimeHealth::run_cooldown_rescue_probes_for_candidates<br/><small>routecodex-v3-runtime/src/provider_failure_runtime_policy/cooldown_rescue.rs</small> | V3ProviderHealthStore::complete_provider_cooldown_probe_failure_with_permit<br/><small>routecodex-v3-provider-responses/src/health.rs</small> | `v3.provider_global_subscription_probe` |
| `v3-provider-global-probe-02-persistent` | `V3ServerAggregateLifecycle` → `V3ProviderGlobalProbeExecution` | anchored | spawn_v3_server_aggregate<br/><small>routecodex-v3-server/src/lib.rs</small> | V3ProviderFailureRuntimeHealth::run_due_provider_health_probes<br/><small>routecodex-v3-runtime/src/provider_failure_runtime_policy.rs</small> | `v3.provider_global_subscription_probe` |
| `v3-provider-global-probe-03` | `V3Error02Classified` → `V3ProviderHealthStore` | anchored | execute_v3_responses_relay_runtime_inner<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_relay_runtime_inner.rs</small> | V3ProviderFailureRuntimeHealth::record_provider_global_health_for_classified_error<br/><small>routecodex-v3-runtime/src/provider_failure_global_probe.rs</small> | `v3.provider_global_subscription_probe` |
| `v3-provider-global-probe-error-classification` | `V3Error01SourceRaised` → `V3Error02Classified` | anchored | execute_v3_responses_relay_runtime_inner<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_relay_runtime_inner.rs</small> | build_v3_error_02_classified_from_v3_error_01_with_provider_global_policy<br/><small>routecodex-v3-error/src/lib.rs</small> | `v3.provider_global_subscription_probe` |

## v3.tool_thinking_hook_skeleton.mainline

Req04 atomically compiles one strict provider-facing tool_thinking_json_v2 contract requiring reason and goal_alignment_confidence, never injects or requests model_id, wraps eligible free-form custom tools, and emits request-local typed custom provenance; protocol projections preserve complete schemas and parameter containers; Resp03 separately accepts reason-only output for compatibility, removes active reason/confidence only after valid reason authorization, independently strips legacy model_id at identified native tool-call envelope/parameter boundaries, mechanically restores valid custom shape, preserves malformed custom wrappers, finalizes one typed turn result, and projects one separate normal reasoning item without changing provider-native reasoning.

Owner feature: `v3.tool_thinking_hook_skeleton`

```mermaid
flowchart TD
  subgraph c_73_v3_tool_thinking_hook_skeleton_mainline_m_v3_runtime["v3-runtime"]
    c_73_v3_tool_thinking_hook_skeleton_mainline_2["v3-runtime<br/>execute_v3_direct_runtime_kernel_core_with_key_catalog<br/><small>routecodex-v3-runtime/src/kernel/v3_direct_core.rs</small>"]
    c_73_v3_tool_thinking_hook_skeleton_mainline_3["v3-runtime<br/>V3ChatDirectCodec::run_route<br/><small>routecodex-v3-runtime/src/kernel/v3_direct_protocol_codec.rs</small>"]
    c_73_v3_tool_thinking_hook_skeleton_mainline_12["v3-runtime<br/>responses_direct_response_projection_hook_with_context<br/><small>routecodex-v3-runtime/src/hooks.rs</small>"]
    c_73_v3_tool_thinking_hook_skeleton_mainline_14["v3-runtime<br/>V3DirectSseContentConsumer::consume<br/><small>routecodex-v3-runtime/src/kernel/direct_sse_consumers.rs</small>"]
  end
  subgraph c_73_v3_tool_thinking_hook_skeleton_mainline_m_v3_runtime__hub_v1["v3-runtime::hub_v1"]
    c_73_v3_tool_thinking_hook_skeleton_mainline_0["v3-runtime::hub_v1<br/>V3HubRelayRequestHooks::run_from_normalized_with_events<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_request.rs</small>"]
    c_73_v3_tool_thinking_hook_skeleton_mainline_1["v3-runtime::hub_v1<br/>compile_v3_tool_thinking_turn_context_at_req04<br/><small>routecodex-v3-runtime/src/hub_v1/operators/chat_process_resp/tool_thinking_hooks.rs</small>"]
    c_73_v3_tool_thinking_hook_skeleton_mainline_4["v3-runtime::hub_v1<br/>project_v3_operation_runner_standard_provider_request<br/><small>routecodex-v3-runtime/src/hub_v1/req_outbound_07_provider_semantic.rs</small>"]
    c_73_v3_tool_thinking_hook_skeleton_mainline_5["v3-runtime::hub_v1<br/>build_v3_openai_chat_standard_request_from_chat_canonical_recording<br/><small>routecodex-v3-runtime/src/hub_v1/operators/outbound_format/request_outbound_format.rs</small>"]
    c_73_v3_tool_thinking_hook_skeleton_mainline_6["v3-runtime::hub_v1<br/>run_json_response_hooks<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_relay_json_hooks.rs</small>"]
    c_73_v3_tool_thinking_hook_skeleton_mainline_7["v3-runtime::hub_v1<br/>build_v3_responses_provider_response_from_openai_chat_payload<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_openai_chat_conversion.rs</small>"]
    c_73_v3_tool_thinking_hook_skeleton_mainline_8["v3-runtime::hub_v1<br/>project_v3_anthropic_message_as_responses_response_with_context<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/anthropic/anthropic_codec.rs</small>"]
    c_73_v3_tool_thinking_hook_skeleton_mainline_9["v3-runtime::hub_v1<br/>anthropic_tool_use_as_responses_call<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/anthropic/anthropic_codec_tool_projection.rs</small>"]
    c_73_v3_tool_thinking_hook_skeleton_mainline_10["v3-runtime::hub_v1<br/>V3HubRelayResponseHookRegistry::govern<br/><small>routecodex-v3-runtime/src/hub_v1/resp_chat_process_03_governed.rs</small>"]
    c_73_v3_tool_thinking_hook_skeleton_mainline_11["v3-runtime::hub_v1<br/>govern_v3_hub_relay_response<br/><small>routecodex-v3-runtime/src/hub_v1/resp_chat_process_03_governed.rs</small>"]
    c_73_v3_tool_thinking_hook_skeleton_mainline_13["v3-runtime::hub_v1<br/>strip_v3_tool_thinking_fields_from_json_at_resp03<br/><small>routecodex-v3-runtime/src/hub_v1/resp_chat_process_03_governed.rs</small>"]
    c_73_v3_tool_thinking_hook_skeleton_mainline_15["v3-runtime::hub_v1<br/>map_v3_tool_thinking_stream_event_at_resp03<br/><small>routecodex-v3-runtime/src/hub_v1/resp_chat_process_03_governed.rs</small>"]
  end
  c_73_v3_tool_thinking_hook_skeleton_mainline_0 -->|v3-tool-thinking-req04-relay-contract<br/>V3HubReqInbound02Normalized → V3HubReqChatProcess04Governed| c_73_v3_tool_thinking_hook_skeleton_mainline_1
  c_73_v3_tool_thinking_hook_skeleton_mainline_2 -->|v3-tool-thinking-req04-direct-chat<br/>V3Execution11ProtocolDecision → V3ChatDirect11Policy| c_73_v3_tool_thinking_hook_skeleton_mainline_3
  c_73_v3_tool_thinking_hook_skeleton_mainline_4 -->|v3-tool-thinking-provider-schema-preservation<br/>V3HubReqOutbound07ProviderSemantic → ProviderReqCompat06ProviderCompat| c_73_v3_tool_thinking_hook_skeleton_mainline_5
  c_73_v3_tool_thinking_hook_skeleton_mainline_6 -->|v3-tool-thinking-resp02-preserve-custom-arguments<br/>ProviderRespCompat02ProviderCompat → V3HubRespInbound02Normalized| c_73_v3_tool_thinking_hook_skeleton_mainline_7
  c_73_v3_tool_thinking_hook_skeleton_mainline_8 -->|v3-tool-thinking-resp02-preserve-anthropic-input<br/>ProviderRespCompat02ProviderCompat → V3HubRespInbound02Normalized| c_73_v3_tool_thinking_hook_skeleton_mainline_9
  c_73_v3_tool_thinking_hook_skeleton_mainline_10 -->|v3-tool-thinking-resp03-relay<br/>V3HubRespInbound02Normalized → V3HubRespChatProcess03Governed| c_73_v3_tool_thinking_hook_skeleton_mainline_11
  c_73_v3_tool_thinking_hook_skeleton_mainline_12 -->|v3-tool-thinking-resp03-json<br/>V3ProviderResp14Raw → V3DirectResp14ProviderProjectionPrepared| c_73_v3_tool_thinking_hook_skeleton_mainline_13
  c_73_v3_tool_thinking_hook_skeleton_mainline_14 -->|v3-tool-thinking-resp03-sse<br/>V3ProviderResp14Raw → V3DirectResp14ProviderProjectionPrepared| c_73_v3_tool_thinking_hook_skeleton_mainline_15
```

| Step | Node edge | Status | Caller | Callee | Owner |
| --- | --- | --- | --- | --- | --- |
| `v3-tool-thinking-req04-relay-contract` | `V3HubReqInbound02Normalized` → `V3HubReqChatProcess04Governed` | anchored | V3HubRelayRequestHooks::run_from_normalized_with_events<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_request.rs</small> | compile_v3_tool_thinking_turn_context_at_req04<br/><small>routecodex-v3-runtime/src/hub_v1/operators/chat_process_resp/tool_thinking_hooks.rs</small> | `v3.tool_thinking_hook_skeleton` |
| `v3-tool-thinking-req04-direct-chat` | `V3Execution11ProtocolDecision` → `V3ChatDirect11Policy` | anchored | execute_v3_direct_runtime_kernel_core_with_key_catalog<br/><small>routecodex-v3-runtime/src/kernel/v3_direct_core.rs</small> | V3ChatDirectCodec::run_route<br/><small>routecodex-v3-runtime/src/kernel/v3_direct_protocol_codec.rs</small> | `v3.tool_thinking_hook_skeleton` |
| `v3-tool-thinking-provider-schema-preservation` | `V3HubReqOutbound07ProviderSemantic` → `ProviderReqCompat06ProviderCompat` | anchored | project_v3_operation_runner_standard_provider_request<br/><small>routecodex-v3-runtime/src/hub_v1/req_outbound_07_provider_semantic.rs</small> | build_v3_openai_chat_standard_request_from_chat_canonical_recording<br/><small>routecodex-v3-runtime/src/hub_v1/operators/outbound_format/request_outbound_format.rs</small> | `v3.tool_thinking_hook_skeleton` |
| `v3-tool-thinking-resp02-preserve-custom-arguments` | `ProviderRespCompat02ProviderCompat` → `V3HubRespInbound02Normalized` | anchored | run_json_response_hooks<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_relay_json_hooks.rs</small> | build_v3_responses_provider_response_from_openai_chat_payload<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_openai_chat_conversion.rs</small> | `v3.tool_thinking_hook_skeleton` |
| `v3-tool-thinking-resp02-preserve-anthropic-input` | `ProviderRespCompat02ProviderCompat` → `V3HubRespInbound02Normalized` | anchored | project_v3_anthropic_message_as_responses_response_with_context<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/anthropic/anthropic_codec.rs</small> | anthropic_tool_use_as_responses_call<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/anthropic/anthropic_codec_tool_projection.rs</small> | `v3.tool_thinking_hook_skeleton` |
| `v3-tool-thinking-resp03-relay` | `V3HubRespInbound02Normalized` → `V3HubRespChatProcess03Governed` | anchored | V3HubRelayResponseHookRegistry::govern<br/><small>routecodex-v3-runtime/src/hub_v1/resp_chat_process_03_governed.rs</small> | govern_v3_hub_relay_response<br/><small>routecodex-v3-runtime/src/hub_v1/resp_chat_process_03_governed.rs</small> | `v3.tool_thinking_hook_skeleton` |
| `v3-tool-thinking-resp03-json` | `V3ProviderResp14Raw` → `V3DirectResp14ProviderProjectionPrepared` | anchored | responses_direct_response_projection_hook_with_context<br/><small>routecodex-v3-runtime/src/hooks.rs</small> | strip_v3_tool_thinking_fields_from_json_at_resp03<br/><small>routecodex-v3-runtime/src/hub_v1/resp_chat_process_03_governed.rs</small> | `v3.tool_thinking_hook_skeleton` |
| `v3-tool-thinking-resp03-sse` | `V3ProviderResp14Raw` → `V3DirectResp14ProviderProjectionPrepared` | anchored | V3DirectSseContentConsumer::consume<br/><small>routecodex-v3-runtime/src/kernel/direct_sse_consumers.rs</small> | map_v3_tool_thinking_stream_event_at_resp03<br/><small>routecodex-v3-runtime/src/hub_v1/resp_chat_process_03_governed.rs</small> | `v3.tool_thinking_hook_skeleton` |

## v3.server.internal_observability_projection

Server-owned typed diagnostic projection appends every lifecycle update to a per-listener JSONL store; the store atomically reclaims oldest raw rows at its bounded history limit; Admin reads the retained raw lifecycle rows, projects failed provider attempts, and folds terminal state without SSE or poll transport.

Owner feature: `v3.server_internal_observability_projection`

```mermaid
flowchart TD
  subgraph c_74_v3_server_internal_observability_projection_m_routecodex_v3_admin["routecodex-v3-admin"]
    c_74_v3_server_internal_observability_projection_2["routecodex-v3-admin<br/>records<br/><small>routecodex-v3-admin/src/api/observability.rs</small>"]
  end
  subgraph c_74_v3_server_internal_observability_projection_m_v3_debug["v3-debug"]
    c_74_v3_server_internal_observability_projection_1["v3-debug<br/>v3_webui_observability_append_row<br/><small>routecodex-v3-debug/src/observability_store.rs</small>"]
    c_74_v3_server_internal_observability_projection_3["v3-debug<br/>v3_webui_observability_read_raw_rows_from<br/><small>routecodex-v3-debug/src/observability_store.rs</small>"]
  end
  subgraph c_74_v3_server_internal_observability_projection_m_v3_server["v3-server"]
    c_74_v3_server_internal_observability_projection_0["v3-server<br/>record_v3_observability_event<br/><small>routecodex-v3-server/src/webui_observability/projection.rs</small>"]
  end
  c_74_v3_server_internal_observability_projection_0 -->|v3-server-observability-record<br/>V3ServerConsoleObservation → V3WebuiObservability| c_74_v3_server_internal_observability_projection_1
  c_74_v3_server_internal_observability_projection_2 -->|v3-admin-observability-read<br/>V3WebuiObservabilityStore → V3AdminObservabilityAggregation| c_74_v3_server_internal_observability_projection_3
```

| Step | Node edge | Status | Caller | Callee | Owner |
| --- | --- | --- | --- | --- | --- |
| `v3-server-observability-record` | `V3ServerConsoleObservation` → `V3WebuiObservability` | anchored | record_v3_observability_event<br/><small>routecodex-v3-server/src/webui_observability/projection.rs</small> | v3_webui_observability_append_row<br/><small>routecodex-v3-debug/src/observability_store.rs</small> | `v3.server_internal_observability_projection` |
| `v3-admin-observability-read` | `V3WebuiObservabilityStore` → `V3AdminObservabilityAggregation` | anchored | records<br/><small>routecodex-v3-admin/src/api/observability.rs</small> | v3_webui_observability_read_raw_rows_from<br/><small>routecodex-v3-debug/src/observability_store.rs</small> | `v3.server_internal_observability_projection` |

## v3.admin.observability_status_projection

Admin reads retained observability rows without mutation, derives one terminal display status from the stored Error06 chain and declared legacy error mapping, and returns the same status through records facets, filters, and the served usage view.

Owner feature: `v3.admin_observability_aggregation`

```mermaid
flowchart TD
  subgraph c_75_v3_admin_observability_status_projection_m_routecodex_v3_admin["routecodex-v3-admin"]
    c_75_v3_admin_observability_status_projection_0["routecodex-v3-admin<br/>records<br/><small>routecodex-v3-admin/src/api/observability.rs</small>"]
    c_75_v3_admin_observability_status_projection_1["routecodex-v3-admin<br/>row_status_code<br/><small>routecodex-v3-admin/src/api/observability.rs</small>"]
  end
  subgraph c_75_v3_admin_observability_status_projection_m_v3_admin_webui["v3/admin-webui"]
    c_75_v3_admin_observability_status_projection_2["v3/admin-webui<br/>renderEntriesPanel<br/><small>v3/admin-webui/app/views/usage.js</small>"]
    c_75_v3_admin_observability_status_projection_3["v3/admin-webui<br/>statusText<br/><small>v3/admin-webui/app/views/usage.js</small>"]
  end
  c_75_v3_admin_observability_status_projection_0 -->|v3-admin-observability-status-01<br/>V3AdminObservabilityAggregation → V3AdminErrorRowStatus| c_75_v3_admin_observability_status_projection_1
  c_75_v3_admin_observability_status_projection_2 -->|v3-admin-observability-status-02<br/>V3AdminErrorRowStatus → V3AdminUsageRenderedStatus| c_75_v3_admin_observability_status_projection_3
```

| Step | Node edge | Status | Caller | Callee | Owner |
| --- | --- | --- | --- | --- | --- |
| `v3-admin-observability-status-01` | `V3AdminObservabilityAggregation` → `V3AdminErrorRowStatus` | anchored | records<br/><small>routecodex-v3-admin/src/api/observability.rs</small> | row_status_code<br/><small>routecodex-v3-admin/src/api/observability.rs</small> | `v3.admin_observability_aggregation` |
| `v3-admin-observability-status-02` | `V3AdminErrorRowStatus` → `V3AdminUsageRenderedStatus` | anchored | renderEntriesPanel<br/><small>v3/admin-webui/app/views/usage.js</small> | statusText<br/><small>v3/admin-webui/app/views/usage.js</small> | `v3.admin_observability_aggregation` |

## v3.admin.provider_usage_query

Admin reads bounded diagnostic facts for exact Provider queries or retained detail for the legacy display filter. Request and attempt detail queries can skip the optional provider aggregation while using the same calendar and detail projection.

Owner feature: `v3.admin_observability_aggregation`

```mermaid
flowchart TD
  subgraph c_76_v3_admin_provider_usage_query_m_routecodex_v3_admin["routecodex-v3-admin"]
    c_76_v3_admin_provider_usage_query_0["routecodex-v3-admin<br/>read_provider_usage_facts<br/><small>routecodex-v3-admin/src/api/observability/store_cache.rs</small>"]
    c_76_v3_admin_provider_usage_query_2["routecodex-v3-admin<br/>records<br/><small>routecodex-v3-admin/src/api/observability.rs</small>"]
    c_76_v3_admin_provider_usage_query_3["routecodex-v3-admin<br/>build_provider_usage<br/><small>routecodex-v3-admin/src/api/observability/provider_usage.rs</small>"]
  end
  subgraph c_76_v3_admin_provider_usage_query_m_v3_debug["v3-debug"]
    c_76_v3_admin_provider_usage_query_1["v3-debug<br/>v3_webui_observability_read_provider_usage<br/><small>routecodex-v3-debug/src/observability_store.rs</small>"]
  end
  subgraph c_76_v3_admin_provider_usage_query_m_v3_admin_webui["v3/admin-webui"]
    c_76_v3_admin_provider_usage_query_4["v3/admin-webui<br/>renderStatistics<br/><small>v3/admin-webui/app/views/usage.js</small>"]
    c_76_v3_admin_provider_usage_query_5["v3/admin-webui<br/>renderProviderUsage<br/><small>v3/admin-webui/app/views/usage.js</small>"]
  end
  c_76_v3_admin_provider_usage_query_0 -->|v3-admin-provider-usage-bounded-read<br/>V3AdminObservabilityAggregation → V3AdminProviderUsageFactsRead| c_76_v3_admin_provider_usage_query_1
  c_76_v3_admin_provider_usage_query_2 -->|v3-admin-provider-usage-aggregate<br/>V3AdminObservabilityAggregation → V3AdminProviderUsageQueryResult| c_76_v3_admin_provider_usage_query_3
  c_76_v3_admin_provider_usage_query_4 -->|v3-admin-provider-usage-render<br/>V3AdminProviderUsageQueryResult → V3AdminProviderUsageRendered| c_76_v3_admin_provider_usage_query_5
```

| Step | Node edge | Status | Caller | Callee | Owner |
| --- | --- | --- | --- | --- | --- |
| `v3-admin-provider-usage-bounded-read` | `V3AdminObservabilityAggregation` → `V3AdminProviderUsageFactsRead` | anchored | read_provider_usage_facts<br/><small>routecodex-v3-admin/src/api/observability/store_cache.rs</small> | v3_webui_observability_read_provider_usage<br/><small>routecodex-v3-debug/src/observability_store.rs</small> | `v3.admin_observability_aggregation` |
| `v3-admin-provider-usage-aggregate` | `V3AdminObservabilityAggregation` → `V3AdminProviderUsageQueryResult` | anchored | records<br/><small>routecodex-v3-admin/src/api/observability.rs</small> | build_provider_usage<br/><small>routecodex-v3-admin/src/api/observability/provider_usage.rs</small> | `v3.admin_observability_aggregation` |
| `v3-admin-provider-usage-render` | `V3AdminProviderUsageQueryResult` → `V3AdminProviderUsageRendered` | anchored | renderStatistics<br/><small>v3/admin-webui/app/views/usage.js</small> | renderProviderUsage<br/><small>v3/admin-webui/app/views/usage.js</small> | `v3.admin_observability_aggregation` |

## v3.route_policy.condition_evaluation

Typed turn observations are projected into a bounded history window and evaluated into a route-pool-only policy action before Virtual Router selection. For ordinary requests, history-derived observations remain evidence only and no longer switch the fixed-order matched pool; only the registered compact route object is policy-selectable.

Owner feature: `v3.route_policy_condition_evaluation`

```mermaid
flowchart TD
  subgraph c_77_v3_route_policy_condition_evaluation_m_routecodex_v3_route_classifier["routecodex-v3-route-classifier"]
    c_77_v3_route_policy_condition_evaluation_0["routecodex-v3-route-classifier<br/>V3RouteHistoryWindow::record_turn<br/><small>routecodex-v3-route-classifier/src/policy.rs</small>"]
    c_77_v3_route_policy_condition_evaluation_1["routecodex-v3-route-classifier<br/>V3RouteHistoryWindow::facts<br/><small>routecodex-v3-route-classifier/src/policy.rs</small>"]
    c_77_v3_route_policy_condition_evaluation_2["routecodex-v3-route-classifier<br/>evaluate_v3_route_policies<br/><small>routecodex-v3-route-classifier/src/policy.rs</small>"]
    c_77_v3_route_policy_condition_evaluation_3["routecodex-v3-route-classifier<br/>V3RoutePolicyAction<br/><small>routecodex-v3-route-classifier/src/policy.rs</small>"]
  end
  subgraph c_77_v3_route_policy_condition_evaluation_m_v3_error["v3-error"]
    c_77_v3_route_policy_condition_evaluation_9["v3-error<br/>build_v3_error_01_source_raised_external<br/><small>routecodex-v3-error/src/lib.rs</small>"]
    c_77_v3_route_policy_condition_evaluation_16["v3-error<br/>build_v3_error_02_classified_from_v3_error_01<br/><small>routecodex-v3-error/src/lib.rs</small>"]
  end
  subgraph c_77_v3_route_policy_condition_evaluation_m_v3_provider_responses["v3-provider-responses"]
    c_77_v3_route_policy_condition_evaluation_11["v3-provider-responses<br/>V3ProviderHealthStore::record_provider_failure_in_session_with_policy<br/><small>routecodex-v3-provider-responses/src/health.rs</small>"]
    c_77_v3_route_policy_condition_evaluation_13["v3-provider-responses<br/>V3ProviderHealthStore::record_provider_key_success<br/><small>routecodex-v3-provider-responses/src/health.rs</small>"]
  end
  subgraph c_77_v3_route_policy_condition_evaluation_m_v3_runtime["v3-runtime"]
    c_77_v3_route_policy_condition_evaluation_4["v3-runtime<br/>execute_v3_responses_direct_runtime_kernel_core<br/><small>routecodex-v3-runtime/src/kernel.rs</small>"]
    c_77_v3_route_policy_condition_evaluation_6["v3-runtime<br/>plan_v3_responses_protocol_execution_with_captured_target<br/><small>routecodex-v3-runtime/src/kernel/direct_protocol_plan.rs</small>"]
    c_77_v3_route_policy_condition_evaluation_7["v3-runtime<br/>V3RoutePolicyRuntimeState::commit_request<br/><small>routecodex-v3-runtime/src/route_policy.rs</small>"]
    c_77_v3_route_policy_condition_evaluation_10["v3-runtime<br/>V3ProviderFailureRuntimeHealth::record_provider_failure_record_with_policy<br/><small>routecodex-v3-runtime/src/provider_failure_runtime_policy.rs</small>"]
    c_77_v3_route_policy_condition_evaluation_12["v3-runtime<br/>V3ProviderFailureRuntimeHealth::record_provider_success_in_failure_scope<br/><small>routecodex-v3-runtime/src/provider_failure_runtime_policy.rs</small>"]
    c_77_v3_route_policy_condition_evaluation_14["v3-runtime<br/>record_v3_direct_provider_failure_record<br/><small>routecodex-v3-runtime/src/kernel/direct_runtime_helpers.rs</small>"]
    c_77_v3_route_policy_condition_evaluation_15["v3-runtime<br/>V3ProviderFailureRuntimeHealth::record_provider_global_health_for_classified_error<br/><small>routecodex-v3-runtime/src/provider_failure_global_probe.rs</small>"]
    c_77_v3_route_policy_condition_evaluation_17["v3-runtime<br/>V3ProviderFailureRuntimeHealth::record_post_commit_provider_stream_failure_from_source<br/><small>routecodex-v3-runtime/src/provider_failure_runtime_policy.rs</small>"]
  end
  subgraph c_77_v3_route_policy_condition_evaluation_m_v3_runtime__hub_v1["v3-runtime::hub_v1"]
    c_77_v3_route_policy_condition_evaluation_8["v3-runtime::hub_v1<br/>execute_v3_responses_relay_runtime_inner<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_relay_runtime_inner.rs</small>"]
  end
  subgraph c_77_v3_route_policy_condition_evaluation_m_v3_virtual_router["v3-virtual-router"]
    c_77_v3_route_policy_condition_evaluation_5["v3-virtual-router<br/>V3VirtualRouter::resolve_route_pool_plan<br/><small>routecodex-v3-virtual-router/src/lib.rs</small>"]
  end
  c_77_v3_route_policy_condition_evaluation_0 -->|v3-route-policy-01<br/>V3RouteTurnObservation → V3RouteHistoryWindow| c_77_v3_route_policy_condition_evaluation_1
  c_77_v3_route_policy_condition_evaluation_2 -->|v3-route-policy-02<br/>V3RouteHistoryWindow → V3RoutePolicyAction| c_77_v3_route_policy_condition_evaluation_3
  c_77_v3_route_policy_condition_evaluation_4 -->|v3-route-policy-03<br/>V3RoutePolicyAction → V3Router06RoutePoolResolved| c_77_v3_route_policy_condition_evaluation_5
  c_77_v3_route_policy_condition_evaluation_6 -->|v3-route-policy-04<br/>V3Router05RequestClassified → V3Router06RoutePoolResolved| c_77_v3_route_policy_condition_evaluation_5
  c_77_v3_route_policy_condition_evaluation_7 -->|v3-route-policy-05<br/>V3Router05RequestClassified → V3RouteHistoryWindow| c_77_v3_route_policy_condition_evaluation_0
  c_77_v3_route_policy_condition_evaluation_8 -->|v3-provider-global-probe-relay-error-source<br/>V3HubRespChatProcess03Governed → V3Error01SourceRaised| c_77_v3_route_policy_condition_evaluation_9
  c_77_v3_route_policy_condition_evaluation_10 -->|v3-provider-global-probe-05<br/>V3ProviderFailureRuntimeHealth → V3ProviderHealthStore| c_77_v3_route_policy_condition_evaluation_11
  c_77_v3_route_policy_condition_evaluation_12 -->|v3-provider-global-probe-07<br/>V3ProviderFailureRuntimeHealth → V3ProviderHealthStore| c_77_v3_route_policy_condition_evaluation_13
  c_77_v3_route_policy_condition_evaluation_14 -->|v3-provider-global-probe-08<br/>V3ProviderFailureRuntimeHealth → V3ProviderGlobalSubscriptionFailureObservation| c_77_v3_route_policy_condition_evaluation_15
  c_77_v3_route_policy_condition_evaluation_14 -->|v3-provider-global-probe-direct-error-classification<br/>V3Error01SourceRaised → V3Error02Classified| c_77_v3_route_policy_condition_evaluation_16
  c_77_v3_route_policy_condition_evaluation_17 -->|v3-provider-global-probe-09<br/>V3ProviderGlobalSubscriptionFailureObservation → V3ProviderHealthStore| c_77_v3_route_policy_condition_evaluation_15
  c_77_v3_route_policy_condition_evaluation_17 -->|v3-provider-global-probe-post-commit-error-classification<br/>V3Error01SourceRaised → V3Error02Classified| c_77_v3_route_policy_condition_evaluation_16
```

| Step | Node edge | Status | Caller | Callee | Owner |
| --- | --- | --- | --- | --- | --- |
| `v3-route-policy-01` | `V3RouteTurnObservation` → `V3RouteHistoryWindow` | anchored | V3RouteHistoryWindow::record_turn<br/><small>routecodex-v3-route-classifier/src/policy.rs</small> | V3RouteHistoryWindow::facts<br/><small>routecodex-v3-route-classifier/src/policy.rs</small> | `v3.route_policy_condition_evaluation` |
| `v3-route-policy-02` | `V3RouteHistoryWindow` → `V3RoutePolicyAction` | anchored | evaluate_v3_route_policies<br/><small>routecodex-v3-route-classifier/src/policy.rs</small> | V3RoutePolicyAction<br/><small>routecodex-v3-route-classifier/src/policy.rs</small> | `v3.route_policy_condition_evaluation` |
| `v3-route-policy-03` | `V3RoutePolicyAction` → `V3Router06RoutePoolResolved` | anchored | execute_v3_responses_direct_runtime_kernel_core<br/><small>routecodex-v3-runtime/src/kernel.rs</small> | V3VirtualRouter::resolve_route_pool_plan<br/><small>routecodex-v3-virtual-router/src/lib.rs</small> | `v3.route_policy_condition_evaluation` |
| `v3-route-policy-04` | `V3Router05RequestClassified` → `V3Router06RoutePoolResolved` | anchored | plan_v3_responses_protocol_execution_with_captured_target<br/><small>routecodex-v3-runtime/src/kernel/direct_protocol_plan.rs</small> | V3VirtualRouter::resolve_route_pool_plan<br/><small>routecodex-v3-virtual-router/src/lib.rs</small> | `v3.route_policy_condition_evaluation` |
| `v3-route-policy-05` | `V3Router05RequestClassified` → `V3RouteHistoryWindow` | anchored | V3RoutePolicyRuntimeState::commit_request<br/><small>routecodex-v3-runtime/src/route_policy.rs</small> | V3RouteHistoryWindow::record_turn<br/><small>routecodex-v3-route-classifier/src/policy.rs</small> | `v3.route_policy_condition_evaluation` |
| `v3-provider-global-probe-relay-error-source` | `V3HubRespChatProcess03Governed` → `V3Error01SourceRaised` | anchored | execute_v3_responses_relay_runtime_inner<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_relay_runtime_inner.rs</small> | build_v3_error_01_source_raised_external<br/><small>routecodex-v3-error/src/lib.rs</small> | `v3.provider_global_subscription_probe` |
| `v3-provider-global-probe-05` | `V3ProviderFailureRuntimeHealth` → `V3ProviderHealthStore` | anchored | V3ProviderFailureRuntimeHealth::record_provider_failure_record_with_policy<br/><small>routecodex-v3-runtime/src/provider_failure_runtime_policy.rs</small> | V3ProviderHealthStore::record_provider_failure_in_session_with_policy<br/><small>routecodex-v3-provider-responses/src/health.rs</small> | `v3.provider_global_subscription_probe` |
| `v3-provider-global-probe-07` | `V3ProviderFailureRuntimeHealth` → `V3ProviderHealthStore` | anchored | V3ProviderFailureRuntimeHealth::record_provider_success_in_failure_scope<br/><small>routecodex-v3-runtime/src/provider_failure_runtime_policy.rs</small> | V3ProviderHealthStore::record_provider_key_success<br/><small>routecodex-v3-provider-responses/src/health.rs</small> | `v3.provider_global_subscription_probe` |
| `v3-provider-global-probe-08` | `V3ProviderFailureRuntimeHealth` → `V3ProviderGlobalSubscriptionFailureObservation` | anchored | record_v3_direct_provider_failure_record<br/><small>routecodex-v3-runtime/src/kernel/direct_runtime_helpers.rs</small> | V3ProviderFailureRuntimeHealth::record_provider_global_health_for_classified_error<br/><small>routecodex-v3-runtime/src/provider_failure_global_probe.rs</small> | `v3.provider_global_subscription_probe` |
| `v3-provider-global-probe-direct-error-classification` | `V3Error01SourceRaised` → `V3Error02Classified` | anchored | record_v3_direct_provider_failure_record<br/><small>routecodex-v3-runtime/src/kernel/direct_runtime_helpers.rs</small> | build_v3_error_02_classified_from_v3_error_01<br/><small>routecodex-v3-error/src/lib.rs</small> | `v3.provider_global_subscription_probe` |
| `v3-provider-global-probe-09` | `V3ProviderGlobalSubscriptionFailureObservation` → `V3ProviderHealthStore` | anchored | V3ProviderFailureRuntimeHealth::record_post_commit_provider_stream_failure_from_source<br/><small>routecodex-v3-runtime/src/provider_failure_runtime_policy.rs</small> | V3ProviderFailureRuntimeHealth::record_provider_global_health_for_classified_error<br/><small>routecodex-v3-runtime/src/provider_failure_global_probe.rs</small> | `v3.provider_global_subscription_probe` |
| `v3-provider-global-probe-post-commit-error-classification` | `V3Error01SourceRaised` → `V3Error02Classified` | anchored | V3ProviderFailureRuntimeHealth::record_post_commit_provider_stream_failure_from_source<br/><small>routecodex-v3-runtime/src/provider_failure_runtime_policy.rs</small> | build_v3_error_02_classified_from_v3_error_01<br/><small>routecodex-v3-error/src/lib.rs</small> | `v3.provider_global_subscription_probe` |

## v3.responses_chat_sse_typed_tree

The selected Responses or Chat protocol codec parses SSE data into transport, protocol metadata, and semantic typed nodes; only typed notification and business-content rewrite hooks may observe or mutate the semantic branch.

Owner feature: `v3.responses_chat_sse_typed_tree_refactor`

```mermaid
flowchart TD
  subgraph c_78_v3_responses_chat_sse_typed_tree_m_routecodex_v3_protocols["routecodex-v3-protocols"]
    c_78_v3_responses_chat_sse_typed_tree_1["routecodex-v3-protocols<br/>V3ResponsesJsonDocument::from_json<br/><small>routecodex-v3-protocols/src/sse_trees/responses_sse_tree.rs</small>"]
    c_78_v3_responses_chat_sse_typed_tree_3["routecodex-v3-protocols<br/>V3ResponsesSseProtocolMetadata::from_event<br/><small>routecodex-v3-protocols/src/sse_trees/responses_sse_tree.rs</small>"]
    c_78_v3_responses_chat_sse_typed_tree_4["routecodex-v3-protocols<br/>V3ResponsesSseReducerState::apply_event<br/><small>routecodex-v3-protocols/src/sse_trees/responses_sse_tree.rs</small>"]
    c_78_v3_responses_chat_sse_typed_tree_5["routecodex-v3-protocols<br/>classify_v3_responses_sse_output_item<br/><small>routecodex-v3-protocols/src/sse_trees/responses_sse_tree.rs</small>"]
  end
  subgraph c_78_v3_responses_chat_sse_typed_tree_m_v3_runtime__hub_v1["v3-runtime::hub_v1"]
    c_78_v3_responses_chat_sse_typed_tree_0["v3-runtime::hub_v1<br/>run_json_response_hooks<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_relay_json_hooks.rs</small>"]
    c_78_v3_responses_chat_sse_typed_tree_2["v3-runtime::hub_v1<br/>observe_v3_runtime_responses_sse_semantic_frame_typed_with_hook<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_relay_runtime/responses_provider_event_codec.rs</small>"]
    c_78_v3_responses_chat_sse_typed_tree_6["v3-runtime::hub_v1<br/>run_json_response_hooks_with_invocation_source<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_relay_json_hooks.rs</small>"]
    c_78_v3_responses_chat_sse_typed_tree_7["v3-runtime::hub_v1<br/>project_v3_responses_client_completed_response<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_relay_runtime.rs</small>"]
    c_78_v3_responses_chat_sse_typed_tree_8["v3-runtime::hub_v1<br/>V3HubRelayResponseHookRegistry::typed_sse_catalog<br/><small>routecodex-v3-runtime/src/hub_v1/resp_chat_process_03_governed.rs</small>"]
    c_78_v3_responses_chat_sse_typed_tree_9["v3-runtime::hub_v1<br/>V3RelaySseHookCatalog::rewrite_responses<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_sse_hooks.rs</small>"]
  end
  c_78_v3_responses_chat_sse_typed_tree_0 -->|v3-responses-json-document-01<br/>ProviderRespInbound01Raw → HubRespInbound02Parsed| c_78_v3_responses_chat_sse_typed_tree_1
  c_78_v3_responses_chat_sse_typed_tree_2 -->|v3-responses-sse-tree-01<br/>ProviderRespInbound01Raw → HubRespInbound02Parsed| c_78_v3_responses_chat_sse_typed_tree_3
  c_78_v3_responses_chat_sse_typed_tree_4 -->|v3-responses-sse-tree-02<br/>HubRespInbound02Parsed → HubRespChatProcess03Governed| c_78_v3_responses_chat_sse_typed_tree_5
  c_78_v3_responses_chat_sse_typed_tree_6 -->|v3-responses-sse-tree-03<br/>HubRespChatProcess03Governed → V3HubRespOutbound05ClientSemantic| c_78_v3_responses_chat_sse_typed_tree_7
  c_78_v3_responses_chat_sse_typed_tree_8 -->|v3-responses-relay-typed-hook-catalog-01<br/>HubRespInbound02Parsed → V3HubRespOutbound05ClientSemantic| c_78_v3_responses_chat_sse_typed_tree_9
```

| Step | Node edge | Status | Caller | Callee | Owner |
| --- | --- | --- | --- | --- | --- |
| `v3-responses-json-document-01` | `ProviderRespInbound01Raw` → `HubRespInbound02Parsed` | anchored | run_json_response_hooks<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_relay_json_hooks.rs</small> | V3ResponsesJsonDocument::from_json<br/><small>routecodex-v3-protocols/src/sse_trees/responses_sse_tree.rs</small> | `v3.responses_chat_sse_typed_tree_refactor` |
| `v3-responses-sse-tree-01` | `ProviderRespInbound01Raw` → `HubRespInbound02Parsed` | anchored | observe_v3_runtime_responses_sse_semantic_frame_typed_with_hook<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_relay_runtime/responses_provider_event_codec.rs</small> | V3ResponsesSseProtocolMetadata::from_event<br/><small>routecodex-v3-protocols/src/sse_trees/responses_sse_tree.rs</small> | `v3.responses_chat_sse_typed_tree_refactor` |
| `v3-responses-sse-tree-02` | `HubRespInbound02Parsed` → `HubRespChatProcess03Governed` | anchored | V3ResponsesSseReducerState::apply_event<br/><small>routecodex-v3-protocols/src/sse_trees/responses_sse_tree.rs</small> | classify_v3_responses_sse_output_item<br/><small>routecodex-v3-protocols/src/sse_trees/responses_sse_tree.rs</small> | `v3.responses_chat_sse_typed_tree_refactor` |
| `v3-responses-sse-tree-03` | `HubRespChatProcess03Governed` → `V3HubRespOutbound05ClientSemantic` | runtime_bound | run_json_response_hooks_with_invocation_source<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_relay_json_hooks.rs</small> | project_v3_responses_client_completed_response<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_relay_runtime.rs</small> | `v3.responses_chat_sse_typed_tree_refactor` |
| `v3-responses-relay-typed-hook-catalog-01` | `HubRespInbound02Parsed` → `V3HubRespOutbound05ClientSemantic` | anchored | V3HubRelayResponseHookRegistry::typed_sse_catalog<br/><small>routecodex-v3-runtime/src/hub_v1/resp_chat_process_03_governed.rs</small> | V3RelaySseHookCatalog::rewrite_responses<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_sse_hooks.rs</small> | `v3.responses_chat_sse_typed_tree_refactor` |

## v3.openai_chat_sse_typed_tree

The OpenAI Chat codec keeps chunk transport, protocol metadata, choices, deltas, finish reasons, and tool-call fragments distinct; rewrite hooks can change only business content.

Owner feature: `v3.responses_chat_sse_typed_tree_refactor`

```mermaid
flowchart TD
  subgraph c_79_v3_openai_chat_sse_typed_tree_m_routecodex_v3_protocols["routecodex-v3-protocols"]
    c_79_v3_openai_chat_sse_typed_tree_1["routecodex-v3-protocols<br/>classify_v3_openai_chat_sse_chunk<br/><small>routecodex-v3-protocols/src/sse_trees/openai_chat_sse_tree.rs</small>"]
    c_79_v3_openai_chat_sse_typed_tree_5["routecodex-v3-protocols<br/>V3OpenAiChatJsonDocument::from_json<br/><small>routecodex-v3-protocols/src/sse_trees/openai_chat_sse_tree.rs</small>"]
  end
  subgraph c_79_v3_openai_chat_sse_typed_tree_m_v3_runtime__hub_v1["v3-runtime::hub_v1"]
    c_79_v3_openai_chat_sse_typed_tree_0["v3-runtime::hub_v1<br/>enqueue_sse_client_chunks<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/openai_chat/openai_chat_relay_runtime.rs</small>"]
    c_79_v3_openai_chat_sse_typed_tree_2["v3-runtime::hub_v1<br/>project_json_response<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/openai_chat/openai_chat_relay_runtime.rs</small>"]
    c_79_v3_openai_chat_sse_typed_tree_3["v3-runtime::hub_v1<br/>project_v3_openai_chat_client_response_with_source_terminal<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/openai_chat/openai_chat_codec.rs</small>"]
    c_79_v3_openai_chat_sse_typed_tree_4["v3-runtime::hub_v1<br/>run_json_response_hooks<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_relay_json_hooks.rs</small>"]
    c_79_v3_openai_chat_sse_typed_tree_6["v3-runtime::hub_v1<br/>V3HubRelayResponseHookRegistry::typed_sse_catalog<br/><small>routecodex-v3-runtime/src/hub_v1/resp_chat_process_03_governed.rs</small>"]
    c_79_v3_openai_chat_sse_typed_tree_7["v3-runtime::hub_v1<br/>V3RelaySseHookCatalog::rewrite_chat<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_sse_hooks.rs</small>"]
  end
  c_79_v3_openai_chat_sse_typed_tree_0 -->|v3-chat-sse-tree-01<br/>ProviderRespInbound01Raw → HubRespInbound02Parsed| c_79_v3_openai_chat_sse_typed_tree_1
  c_79_v3_openai_chat_sse_typed_tree_2 -->|v3-chat-sse-tree-02<br/>HubRespChatProcess03Governed → V3HubRespOutbound05ClientSemantic| c_79_v3_openai_chat_sse_typed_tree_3
  c_79_v3_openai_chat_sse_typed_tree_4 -->|v3-chat-json-document-01<br/>ProviderRespInbound01Raw → HubRespInbound02Parsed| c_79_v3_openai_chat_sse_typed_tree_5
  c_79_v3_openai_chat_sse_typed_tree_6 -->|v3-relay-typed-hook-catalog-01<br/>HubRespInbound02Parsed → V3HubRespOutbound05ClientSemantic| c_79_v3_openai_chat_sse_typed_tree_7
```

| Step | Node edge | Status | Caller | Callee | Owner |
| --- | --- | --- | --- | --- | --- |
| `v3-chat-sse-tree-01` | `ProviderRespInbound01Raw` → `HubRespInbound02Parsed` | anchored | enqueue_sse_client_chunks<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/openai_chat/openai_chat_relay_runtime.rs</small> | classify_v3_openai_chat_sse_chunk<br/><small>routecodex-v3-protocols/src/sse_trees/openai_chat_sse_tree.rs</small> | `v3.responses_chat_sse_typed_tree_refactor` |
| `v3-chat-sse-tree-02` | `HubRespChatProcess03Governed` → `V3HubRespOutbound05ClientSemantic` | anchored | project_json_response<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/openai_chat/openai_chat_relay_runtime.rs</small> | project_v3_openai_chat_client_response_with_source_terminal<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/openai_chat/openai_chat_codec.rs</small> | `v3.responses_chat_sse_typed_tree_refactor` |
| `v3-chat-json-document-01` | `ProviderRespInbound01Raw` → `HubRespInbound02Parsed` | anchored | run_json_response_hooks<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_relay_json_hooks.rs</small> | V3OpenAiChatJsonDocument::from_json<br/><small>routecodex-v3-protocols/src/sse_trees/openai_chat_sse_tree.rs</small> | `v3.responses_chat_sse_typed_tree_refactor` |
| `v3-relay-typed-hook-catalog-01` | `HubRespInbound02Parsed` → `V3HubRespOutbound05ClientSemantic` | anchored | V3HubRelayResponseHookRegistry::typed_sse_catalog<br/><small>routecodex-v3-runtime/src/hub_v1/resp_chat_process_03_governed.rs</small> | V3RelaySseHookCatalog::rewrite_chat<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_sse_hooks.rs</small> | `v3.responses_chat_sse_typed_tree_refactor` |

## v3.sse_error_and_direct_consumer_pre_wiring

Direct SSE routes decoder failures through the exported transport-error adapter and response compatibility through the independent object consumer; Relay Responses/Chat materialization and projection now consume the same independent transport boundary and Relay-owned typed hook catalog.

Owner feature: `v3.responses_chat_sse_typed_tree_refactor`

```mermaid
flowchart TD
  subgraph c_80_v3_sse_error_and_direct_consumer_pre_wiring_m_provider_compat_core["provider-compat-core"]
    c_80_v3_sse_error_and_direct_consumer_pre_wiring_9["provider-compat-core<br/>apply_custom_tool_function_sse_event_compat<br/><small>provider-compat-core/src/lib.rs</small>"]
  end
  subgraph c_80_v3_sse_error_and_direct_consumer_pre_wiring_m_routecodex_v3_sse["routecodex-v3-sse"]
    c_80_v3_sse_error_and_direct_consumer_pre_wiring_1["routecodex-v3-sse<br/>SseTransportErrorExport::from<br/><small>routecodex-v3-sse/src/lib.rs</small>"]
  end
  subgraph c_80_v3_sse_error_and_direct_consumer_pre_wiring_m_v3_runtime["v3-runtime"]
    c_80_v3_sse_error_and_direct_consumer_pre_wiring_0["v3-runtime<br/>build_v3_sse_transport_error_source<br/><small>routecodex-v3-runtime/src/kernel/direct_sse_consumers.rs</small>"]
    c_80_v3_sse_error_and_direct_consumer_pre_wiring_2["v3-runtime<br/>V3DirectSseContentConsumer::consume<br/><small>routecodex-v3-runtime/src/kernel/direct_sse_consumers.rs</small>"]
    c_80_v3_sse_error_and_direct_consumer_pre_wiring_3["v3-runtime<br/>process_sse_object_frame<br/><small>routecodex-v3-runtime/src/sse_object_pipeline.rs</small>"]
    c_80_v3_sse_error_and_direct_consumer_pre_wiring_4["v3-runtime<br/>project_direct_typed_protocol_data<br/><small>routecodex-v3-runtime/src/kernel/direct_sse_consumers.rs</small>"]
    c_80_v3_sse_error_and_direct_consumer_pre_wiring_5["v3-runtime<br/>apply_direct_provider_response_compat<br/><small>routecodex-v3-runtime/src/shared_parts/mod.rs</small>"]
    c_80_v3_sse_error_and_direct_consumer_pre_wiring_6["v3-runtime<br/>project_provider_raw_to_client_payload_inner<br/><small>routecodex-v3-runtime/src/shared_parts/mod.rs</small>"]
    c_80_v3_sse_error_and_direct_consumer_pre_wiring_7["v3-runtime<br/>V3DirectSseTypedHookCatalog::with_responses<br/><small>routecodex-v3-runtime/src/kernel/direct_sse_consumers.rs</small>"]
    c_80_v3_sse_error_and_direct_consumer_pre_wiring_8["v3-runtime<br/>apply_custom_tool_function_sse_frame<br/><small>routecodex-v3-runtime/src/shared_custom_tool_function_sse.rs</small>"]
  end
  c_80_v3_sse_error_and_direct_consumer_pre_wiring_0 -->|v3-sse-error-export-01<br/>V3ProviderResp14Raw → ErrorErr01SourceRaised| c_80_v3_sse_error_and_direct_consumer_pre_wiring_1
  c_80_v3_sse_error_and_direct_consumer_pre_wiring_2 -->|v3-direct-content-consumer-01<br/>V3ProviderResp14Raw → V3DirectResp14ProviderProjectionPrepared| c_80_v3_sse_error_and_direct_consumer_pre_wiring_3
  c_80_v3_sse_error_and_direct_consumer_pre_wiring_2 -->|v3-direct-typed-projection-01<br/>V3DirectResp14ProviderProjectionPrepared → V3DirectResp14TypedProtocolData| c_80_v3_sse_error_and_direct_consumer_pre_wiring_4
  c_80_v3_sse_error_and_direct_consumer_pre_wiring_2 -->|v3-direct-sse-provider-response-compat-01<br/>V3DirectResp14TypedProtocolData → V3DirectResp15ClientPayloadReady| c_80_v3_sse_error_and_direct_consumer_pre_wiring_5
  c_80_v3_sse_error_and_direct_consumer_pre_wiring_6 -->|v3-direct-provider-response-compat-01<br/>V3ProviderResp14Raw → V3DirectResp14ProviderProjectionPrepared| c_80_v3_sse_error_and_direct_consumer_pre_wiring_5
  c_80_v3_sse_error_and_direct_consumer_pre_wiring_2 -->|v3-direct-typed-hook-catalog-01<br/>V3ProviderResp14Raw → V3DirectResp14ProviderProjectionPrepared| c_80_v3_sse_error_and_direct_consumer_pre_wiring_7
  c_80_v3_sse_error_and_direct_consumer_pre_wiring_8 -->|v3-provider-compat-custom-tool-function-sse-01<br/>V3ProviderResp14Raw → V3DirectResp15ClientPayloadReady| c_80_v3_sse_error_and_direct_consumer_pre_wiring_9
```

| Step | Node edge | Status | Caller | Callee | Owner |
| --- | --- | --- | --- | --- | --- |
| `v3-sse-error-export-01` | `V3ProviderResp14Raw` → `ErrorErr01SourceRaised` | anchored | build_v3_sse_transport_error_source<br/><small>routecodex-v3-runtime/src/kernel/direct_sse_consumers.rs</small> | SseTransportErrorExport::from<br/><small>routecodex-v3-sse/src/lib.rs</small> | `v3.responses_chat_sse_typed_tree_refactor` |
| `v3-direct-content-consumer-01` | `V3ProviderResp14Raw` → `V3DirectResp14ProviderProjectionPrepared` | anchored | V3DirectSseContentConsumer::consume<br/><small>routecodex-v3-runtime/src/kernel/direct_sse_consumers.rs</small> | process_sse_object_frame<br/><small>routecodex-v3-runtime/src/sse_object_pipeline.rs</small> | `v3.responses_chat_sse_typed_tree_refactor` |
| `v3-direct-typed-projection-01` | `V3DirectResp14ProviderProjectionPrepared` → `V3DirectResp14TypedProtocolData` | anchored | V3DirectSseContentConsumer::consume<br/><small>routecodex-v3-runtime/src/kernel/direct_sse_consumers.rs</small> | project_direct_typed_protocol_data<br/><small>routecodex-v3-runtime/src/kernel/direct_sse_consumers.rs</small> | `v3.responses_chat_sse_typed_tree_refactor` |
| `v3-direct-sse-provider-response-compat-01` | `V3DirectResp14TypedProtocolData` → `V3DirectResp15ClientPayloadReady` | anchored | V3DirectSseContentConsumer::consume<br/><small>routecodex-v3-runtime/src/kernel/direct_sse_consumers.rs</small> | apply_direct_provider_response_compat<br/><small>routecodex-v3-runtime/src/shared_parts/mod.rs</small> | `v3.responses_chat_sse_typed_tree_refactor` |
| `v3-direct-provider-response-compat-01` | `V3ProviderResp14Raw` → `V3DirectResp14ProviderProjectionPrepared` | anchored | project_provider_raw_to_client_payload_inner<br/><small>routecodex-v3-runtime/src/shared_parts/mod.rs</small> | apply_direct_provider_response_compat<br/><small>routecodex-v3-runtime/src/shared_parts/mod.rs</small> | `v3.responses_chat_sse_typed_tree_refactor` |
| `v3-direct-typed-hook-catalog-01` | `V3ProviderResp14Raw` → `V3DirectResp14ProviderProjectionPrepared` | anchored | V3DirectSseContentConsumer::consume<br/><small>routecodex-v3-runtime/src/kernel/direct_sse_consumers.rs</small> | V3DirectSseTypedHookCatalog::with_responses<br/><small>routecodex-v3-runtime/src/kernel/direct_sse_consumers.rs</small> | `v3.responses_chat_sse_typed_tree_refactor` |
| `v3-provider-compat-custom-tool-function-sse-01` | `V3ProviderResp14Raw` → `V3DirectResp15ClientPayloadReady` | anchored | apply_custom_tool_function_sse_frame<br/><small>routecodex-v3-runtime/src/shared_custom_tool_function_sse.rs</small> | apply_custom_tool_function_sse_event_compat<br/><small>provider-compat-core/src/lib.rs</small> | `v3.provider_compat_profile_loading` |

## v3.runtime_restart_handoff_skeleton

Stable server response-body ownership drains or hands off in-flight requests across canonical Runtime Child replacement; every HTTP keep-alive request owns a fresh closeout cycle without changing the frozen execution plan or leaking provider frames.

Owner feature: `v3.runtime_restart_handoff_skeleton`
Manifest: `docs/architecture/manifests/v3.runtime_restart_handoff_skeleton.yml`

```mermaid
flowchart TD
  subgraph c_81_v3_runtime_restart_handoff_skeleton_m_v3_server["v3-server"]
    c_81_v3_runtime_restart_handoff_skeleton_0["v3-server<br/>serve_v3_front_http_connection<br/><small>routecodex-v3-server/src/restart_handoff.rs</small>"]
    c_81_v3_runtime_restart_handoff_skeleton_1["v3-server<br/>V3ClientTransportObservation::prepared<br/><small>routecodex-v3-server/src/client_transport_observation.rs</small>"]
    c_81_v3_runtime_restart_handoff_skeleton_2["v3-server<br/>V3StableFrontSocket::spawn<br/><small>routecodex-v3-server/src/restart_handoff.rs</small>"]
    c_81_v3_runtime_restart_handoff_skeleton_3["v3-server<br/>V3ClientTransportObservation::wrote<br/><small>routecodex-v3-server/src/client_transport_observation.rs</small>"]
    c_81_v3_runtime_restart_handoff_skeleton_4["v3-server<br/>V3FrontRequestLease<br/><small>routecodex-v3-server/src/restart_handoff.rs</small>"]
    c_81_v3_runtime_restart_handoff_skeleton_5["v3-server<br/>V3FrontRequestLeaseKey<br/><small>routecodex-v3-server/src/restart_handoff.rs</small>"]
    c_81_v3_runtime_restart_handoff_skeleton_6["v3-server<br/>V3ServerAggregateHandle::prepare_for_exec<br/><small>routecodex-v3-server/src/lib.rs</small>"]
    c_81_v3_runtime_restart_handoff_skeleton_7["v3-server<br/>V3ServerRequestActivityGate::begin_maintenance<br/><small>routecodex-v3-server/src/session_admission.rs</small>"]
  end
  c_81_v3_runtime_restart_handoff_skeleton_0 -->|v3-front-client-observation-01<br/>V3Front01StableRequestOwner → V3ClientTransportObservation| c_81_v3_runtime_restart_handoff_skeleton_1
  c_81_v3_runtime_restart_handoff_skeleton_2 -->|v3-front-client-observation-02<br/>V3StableFrontSocket → V3ClientTransportObservation| c_81_v3_runtime_restart_handoff_skeleton_3
  c_81_v3_runtime_restart_handoff_skeleton_4 -->|v3-runtime-restart-handoff-01<br/>V3Front01StableRequestOwner → V3Front02RequestLeaseBound| c_81_v3_runtime_restart_handoff_skeleton_5
  c_81_v3_runtime_restart_handoff_skeleton_6 -->|v3-runtime-restart-handoff-02<br/>V3Front02RequestLeaseBound → V3Front08ClientTerminalOrError| c_81_v3_runtime_restart_handoff_skeleton_7
```

| Step | Node edge | Status | Caller | Callee | Owner |
| --- | --- | --- | --- | --- | --- |
| `v3-front-client-observation-01` | `V3Front01StableRequestOwner` → `V3ClientTransportObservation` | anchored | serve_v3_front_http_connection<br/><small>routecodex-v3-server/src/restart_handoff.rs</small> | V3ClientTransportObservation::prepared<br/><small>routecodex-v3-server/src/client_transport_observation.rs</small> | `v3.runtime_restart_handoff_skeleton` |
| `v3-front-client-observation-02` | `V3StableFrontSocket` → `V3ClientTransportObservation` | anchored | V3StableFrontSocket::spawn<br/><small>routecodex-v3-server/src/restart_handoff.rs</small> | V3ClientTransportObservation::wrote<br/><small>routecodex-v3-server/src/client_transport_observation.rs</small> | `v3.runtime_restart_handoff_skeleton` |
| `v3-runtime-restart-handoff-01` | `V3Front01StableRequestOwner` → `V3Front02RequestLeaseBound` | runtime_bound | V3FrontRequestLease<br/><small>routecodex-v3-server/src/restart_handoff.rs</small> | V3FrontRequestLeaseKey<br/><small>routecodex-v3-server/src/restart_handoff.rs</small> | `v3.runtime_restart_handoff_skeleton` |
| `v3-runtime-restart-handoff-02` | `V3Front02RequestLeaseBound` → `V3Front08ClientTerminalOrError` | runtime_bound | V3ServerAggregateHandle::prepare_for_exec<br/><small>routecodex-v3-server/src/lib.rs</small> | V3ServerRequestActivityGate::begin_maintenance<br/><small>routecodex-v3-server/src/session_admission.rs</small> | `v3.runtime_restart_handoff_skeleton` |

## v3.direct_sse_accept_skeleton

Protocol-typed client SSE establishes a shared Front transport channel and heartbeat before the execution-plan-selected Direct or Relay attempt finishes. Runtime buffers each attempt until accepted business frames can cross once; Error may instead qualify a complete real non-2xx response from the actual exhausted final identity for entry-protocol projection before business commit. A transport-only head is not business commit. All other terminal failures abort only the affected transport without a fabricated error frame, reparsed HTTP JSON or completion.

Owner feature: `v3.direct_sse_accept_skeleton`
Manifest: `docs/architecture/manifests/v3.direct_sse_accept_skeleton.mainline.yml`

```mermaid
flowchart TD
  subgraph c_82_v3_direct_sse_accept_skeleton_m_v3_runtime["v3-runtime"]
    c_82_v3_direct_sse_accept_skeleton_3["v3-runtime<br/>execute_v3_responses_direct_runtime_kernel<br/><small>routecodex-v3-runtime/src/kernel.rs</small>"]
    c_82_v3_direct_sse_accept_skeleton_4["v3-runtime<br/>V3HookRegistry::direct_sse_typed_hooks<br/><small>routecodex-v3-runtime/src/hooks.rs</small>"]
  end
  subgraph c_82_v3_direct_sse_accept_skeleton_m_v3_server["v3-server"]
    c_82_v3_direct_sse_accept_skeleton_0["v3-server<br/>pending_endpoint_after_json_parse<br/><small>routecodex-v3-server/src/endpoint_handlers.rs</small>"]
    c_82_v3_direct_sse_accept_skeleton_1["v3-server<br/>pending_endpoint_after_json_parse_inner<br/><small>routecodex-v3-server/src/endpoint_handlers.rs</small>"]
    c_82_v3_direct_sse_accept_skeleton_2["v3-server<br/>v3_io_sse_body<br/><small>routecodex-v3-server/src/frame_builders.rs</small>"]
  end
  c_82_v3_direct_sse_accept_skeleton_0 -->|v3-direct-sse-accept-skeleton-01<br/>V3DirectSseAccept01ClientChannel → V3DirectSseAccept02RuntimeWorker| c_82_v3_direct_sse_accept_skeleton_1
  c_82_v3_direct_sse_accept_skeleton_1 -->|v3-direct-sse-accept-skeleton-02<br/>V3DirectSseAccept02RuntimeWorker → V3DirectSseAccept03ProjectedClientFrame| c_82_v3_direct_sse_accept_skeleton_2
  c_82_v3_direct_sse_accept_skeleton_3 -->|v3-direct-typed-hook-catalog-02<br/>V3DirectResp14ProviderProjectionPrepared → V3DirectResp14TypedHookCatalog| c_82_v3_direct_sse_accept_skeleton_4
```

| Step | Node edge | Status | Caller | Callee | Owner |
| --- | --- | --- | --- | --- | --- |
| `v3-direct-sse-accept-skeleton-01` | `V3DirectSseAccept01ClientChannel` → `V3DirectSseAccept02RuntimeWorker` | anchored | pending_endpoint_after_json_parse<br/><small>routecodex-v3-server/src/endpoint_handlers.rs</small> | pending_endpoint_after_json_parse_inner<br/><small>routecodex-v3-server/src/endpoint_handlers.rs</small> | `v3.direct_sse_accept_skeleton` |
| `v3-direct-sse-accept-skeleton-02` | `V3DirectSseAccept02RuntimeWorker` → `V3DirectSseAccept03ProjectedClientFrame` | anchored | pending_endpoint_after_json_parse_inner<br/><small>routecodex-v3-server/src/endpoint_handlers.rs</small> | v3_io_sse_body<br/><small>routecodex-v3-server/src/frame_builders.rs</small> | `v3.direct_sse_accept_skeleton` |
| `v3-direct-typed-hook-catalog-02` | `V3DirectResp14ProviderProjectionPrepared` → `V3DirectResp14TypedHookCatalog` | anchored | execute_v3_responses_direct_runtime_kernel<br/><small>routecodex-v3-runtime/src/kernel.rs</small> | V3HookRegistry::direct_sse_typed_hooks<br/><small>routecodex-v3-runtime/src/hooks.rs</small> | `v3.responses_chat_sse_typed_tree_refactor` |

## v3.responses_direct_full_attempt_commit

Direct and Responses Relay provider SSE attempts remain private until a valid protocol terminal, complete response governance and deliverability. Failure enters the existing Error chain before reselection. Client disconnect ends the request through the Front-owned cancellation path.

Owner feature: `v3.responses_direct_full_attempt_commit`
Manifest: `docs/architecture/manifests/v3.direct_sse_accept_skeleton.mainline.yml`

```mermaid
flowchart TD
  subgraph c_83_v3_responses_direct_full_attempt_commit_m_v3_runtime["v3-runtime"]
    c_83_v3_responses_direct_full_attempt_commit_0["v3-runtime<br/>collect_direct_sse_attempt<br/><small>routecodex-v3-runtime/src/kernel/direct_runtime_helpers_stream.rs</small>"]
    c_83_v3_responses_direct_full_attempt_commit_1["v3-runtime<br/>V3CommittedClientSseBuilder::push<br/><small>routecodex-v3-runtime/src/execution_control.rs</small>"]
    c_83_v3_responses_direct_full_attempt_commit_2["v3-runtime<br/>seal_direct_sse_attempt<br/><small>routecodex-v3-runtime/src/kernel/direct_runtime_helpers_stream.rs</small>"]
    c_83_v3_responses_direct_full_attempt_commit_3["v3-runtime<br/>V3CommittedClientSseBuilder::seal_after_validated_terminal<br/><small>routecodex-v3-runtime/src/execution_control.rs</small>"]
  end
  subgraph c_83_v3_responses_direct_full_attempt_commit_m_v3_runtime__hub_v1["v3-runtime::hub_v1"]
    c_83_v3_responses_direct_full_attempt_commit_4["v3-runtime::hub_v1<br/>execute_v3_responses_relay_runtime_inner<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_relay_runtime_inner.rs</small>"]
    c_83_v3_responses_direct_full_attempt_commit_5["v3-runtime::hub_v1<br/>build_v3_hub_resp_inbound_02_from_provider_stream_events_for_protocol_with_context<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_relay_runtime/provider_stream_materialization.rs</small>"]
  end
  c_83_v3_responses_direct_full_attempt_commit_0 -->|v3-direct-sse-full-attempt-buffer<br/>V3ProviderResp14Raw → V3DirectResp14ProviderProjectionPrepared| c_83_v3_responses_direct_full_attempt_commit_1
  c_83_v3_responses_direct_full_attempt_commit_2 -->|v3-direct-sse-seal-accepted-attempt<br/>V3DirectResp14ProviderProjectionPrepared → V3DirectSseAccept03ProjectedClientFrame| c_83_v3_responses_direct_full_attempt_commit_3
  c_83_v3_responses_direct_full_attempt_commit_4 -->|v3-responses-relay-sse-full-attempt-materialization<br/>V3ProviderRespInbound01Raw → V3HubRespInbound02Normalized| c_83_v3_responses_direct_full_attempt_commit_5
```

| Step | Node edge | Status | Caller | Callee | Owner |
| --- | --- | --- | --- | --- | --- |
| `v3-direct-sse-full-attempt-buffer` | `V3ProviderResp14Raw` → `V3DirectResp14ProviderProjectionPrepared` | anchored | collect_direct_sse_attempt<br/><small>routecodex-v3-runtime/src/kernel/direct_runtime_helpers_stream.rs</small> | V3CommittedClientSseBuilder::push<br/><small>routecodex-v3-runtime/src/execution_control.rs</small> | `v3.responses_direct_full_attempt_commit` |
| `v3-direct-sse-seal-accepted-attempt` | `V3DirectResp14ProviderProjectionPrepared` → `V3DirectSseAccept03ProjectedClientFrame` | anchored | seal_direct_sse_attempt<br/><small>routecodex-v3-runtime/src/kernel/direct_runtime_helpers_stream.rs</small> | V3CommittedClientSseBuilder::seal_after_validated_terminal<br/><small>routecodex-v3-runtime/src/execution_control.rs</small> | `v3.responses_direct_full_attempt_commit` |
| `v3-responses-relay-sse-full-attempt-materialization` | `V3ProviderRespInbound01Raw` → `V3HubRespInbound02Normalized` | anchored | execute_v3_responses_relay_runtime_inner<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_relay_runtime_inner.rs</small> | build_v3_hub_resp_inbound_02_from_provider_stream_events_for_protocol_with_context<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_relay_runtime/provider_stream_materialization.rs</small> | `v3.responses_direct_full_attempt_commit` |

## v3.execution_control_payload_architecture

Active adjacent edges for one resident request lifecycle, bounded attempt storage, sealed success, constant-cost terminal control, and lock-isolated persistence.

Owner feature: `v3.execution_request_lifecycle`
Manifest: `docs/architecture/manifests/v3.execution_control_payload_architecture.mainline.yml`

```mermaid
flowchart TD
  subgraph c_84_v3_execution_control_payload_architecture_m_v3_debug["v3-debug"]
    c_84_v3_execution_control_payload_architecture_13["v3-debug<br/>V3ProviderUsagePersistenceStore::persist_row_before_detail<br/><small>routecodex-v3-debug/src/observability_store.rs</small>"]
    c_84_v3_execution_control_payload_architecture_18["v3-debug<br/>V3ProviderUsagePersistenceStore::close_generation<br/><small>routecodex-v3-debug/src/observability_store.rs</small>"]
  end
  subgraph c_84_v3_execution_control_payload_architecture_m_v3_error["v3-error"]
    c_84_v3_execution_control_payload_architecture_1["v3-error<br/>build_v3_error_05_execution_decision_from_v3_error_04<br/><small>routecodex-v3-error/src/lib.rs</small>"]
  end
  subgraph c_84_v3_execution_control_payload_architecture_m_v3_provider_responses["v3-provider-responses"]
    c_84_v3_execution_control_payload_architecture_8["v3-provider-responses<br/>persist_cooldown_state<br/><small>routecodex-v3-provider-responses/src/health/persistence.rs</small>"]
    c_84_v3_execution_control_payload_architecture_9["v3-provider-responses<br/>V3ProviderHealthPersistenceTicket::enqueue<br/><small>routecodex-v3-provider-responses/src/health/persistence.rs</small>"]
  end
  subgraph c_84_v3_execution_control_payload_architecture_m_v3_runtime["v3-runtime"]
    c_84_v3_execution_control_payload_architecture_0["v3-runtime<br/>execute_v3_direct_runtime_kernel_core_resident<br/><small>routecodex-v3-runtime/src/kernel/v3_direct_core.rs</small>"]
    c_84_v3_execution_control_payload_architecture_2["v3-runtime<br/>V3AttemptBudget::admit_transport_attempt<br/><small>routecodex-v3-runtime/src/execution_control.rs</small>"]
    c_84_v3_execution_control_payload_architecture_3["v3-runtime<br/>collect_direct_sse_attempt<br/><small>routecodex-v3-runtime/src/kernel/direct_runtime_helpers_stream.rs</small>"]
    c_84_v3_execution_control_payload_architecture_4["v3-runtime<br/>V3CommittedClientSseBuilder::push<br/><small>routecodex-v3-runtime/src/execution_control.rs</small>"]
    c_84_v3_execution_control_payload_architecture_7["v3-runtime<br/>V3AttemptSuccessReceipt::from_sealed_sse_attempt<br/><small>routecodex-v3-runtime/src/execution_control.rs</small>"]
  end
  subgraph c_84_v3_execution_control_payload_architecture_m_v3_runtime__hub_v1["v3-runtime::hub_v1"]
    c_84_v3_execution_control_payload_architecture_5["v3-runtime::hub_v1<br/>V3RuntimeStreamObservation::has_semantic_terminal<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_relay_types.rs</small>"]
    c_84_v3_execution_control_payload_architecture_6["v3-runtime::hub_v1<br/>V3RuntimeStreamObservation::semantic_terminal<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_relay_types.rs</small>"]
  end
  subgraph c_84_v3_execution_control_payload_architecture_m_v3_server["v3-server"]
    c_84_v3_execution_control_payload_architecture_10["v3-server<br/>V3WebuiObservability::record_observed<br/><small>routecodex-v3-server/src/webui_observability/persistence.rs</small>"]
    c_84_v3_execution_control_payload_architecture_11["v3-server<br/>V3WebuiObservabilityPersistenceWriter::enqueue<br/><small>routecodex-v3-server/src/webui_observability/persistence.rs</small>"]
    c_84_v3_execution_control_payload_architecture_12["v3-server<br/>V3WebuiObservability::persist_usage_then_detail<br/><small>routecodex-v3-server/src/webui_observability/persistence.rs</small>"]
    c_84_v3_execution_control_payload_architecture_14["v3-server<br/>V3ServerAggregateHandle::close_runtime_persistence<br/><small>routecodex-v3-server/src/lib.rs</small>"]
    c_84_v3_execution_control_payload_architecture_15["v3-server<br/>V3WebuiObservability::close_persistence_async<br/><small>routecodex-v3-server/src/webui_observability/persistence.rs</small>"]
    c_84_v3_execution_control_payload_architecture_16["v3-server<br/>V3WebuiObservabilityPersistenceWriter::finish_close<br/><small>routecodex-v3-server/src/webui_observability/persistence.rs</small>"]
    c_84_v3_execution_control_payload_architecture_17["v3-server<br/>run_v3_webui_observability_persistence_writer<br/><small>routecodex-v3-server/src/webui_observability/persistence.rs</small>"]
  end
  c_84_v3_execution_control_payload_architecture_0 -->|v3-execution-control-target-plan<br/>V3ExecutionControl01RequestAccepted → V3ExecutionControl02RecoveryDecision| c_84_v3_execution_control_payload_architecture_1
  c_84_v3_execution_control_payload_architecture_0 -->|v3-execution-control-attempt-admission<br/>V3ExecutionControl02RecoveryDecision → V3ExecutionControl03AttemptReserved| c_84_v3_execution_control_payload_architecture_2
  c_84_v3_execution_control_payload_architecture_3 -->|v3-execution-control-attempt-stream<br/>V3ExecutionControl03AttemptReserved → V3ExecutionControl04AttemptInFlight| c_84_v3_execution_control_payload_architecture_4
  c_84_v3_execution_control_payload_architecture_5 -->|v3-execution-control-terminal-read<br/>V3ExecutionControl04AttemptInFlight → V3ExecutionControl05AttemptSealed| c_84_v3_execution_control_payload_architecture_6
  c_84_v3_execution_control_payload_architecture_0 -->|v3-execution-control-success-receipt<br/>V3ExecutionControl05AttemptSealed → V3ExecutionControl06SuccessCommitted| c_84_v3_execution_control_payload_architecture_7
  c_84_v3_execution_control_payload_architecture_8 -->|v3-execution-control-health-persistence<br/>V3ExecutionControl06SuccessCommitted → V3ExecutionControl07PersistenceQueued| c_84_v3_execution_control_payload_architecture_9
  c_84_v3_execution_control_payload_architecture_10 -->|v3-execution-control-observability-persistence<br/>V3ExecutionControl06SuccessCommitted → V3ExecutionControl07PersistenceQueued| c_84_v3_execution_control_payload_architecture_11
  c_84_v3_execution_control_payload_architecture_12 -->|v3-observability-provider-usage-persist<br/>V3ExecutionControl07PersistenceQueued → V3ProviderUsagePersistenceDisposition| c_84_v3_execution_control_payload_architecture_13
  c_84_v3_execution_control_payload_architecture_14 -->|v3-observability-provider-usage-terminal-close<br/>V3ProviderUsagePersistenceDisposition → V3ObservabilityWriterTerminalOwned| c_84_v3_execution_control_payload_architecture_15
  c_84_v3_execution_control_payload_architecture_16 -->|v3-observability-provider-usage-writer-shutdown<br/>V3ObservabilityWriterTerminalOwned → V3ObservabilityWriterShutdownReceived| c_84_v3_execution_control_payload_architecture_17
  c_84_v3_execution_control_payload_architecture_17 -->|v3-observability-provider-usage-generation-close<br/>V3ObservabilityWriterShutdownReceived → V3ObservabilityGenerationClosed| c_84_v3_execution_control_payload_architecture_18
```

| Step | Node edge | Status | Caller | Callee | Owner |
| --- | --- | --- | --- | --- | --- |
| `v3-execution-control-target-plan` | `V3ExecutionControl01RequestAccepted` → `V3ExecutionControl02RecoveryDecision` | anchored | execute_v3_direct_runtime_kernel_core_resident<br/><small>routecodex-v3-runtime/src/kernel/v3_direct_core.rs</small> | build_v3_error_05_execution_decision_from_v3_error_04<br/><small>routecodex-v3-error/src/lib.rs</small> | `v3.execution_request_lifecycle` |
| `v3-execution-control-attempt-admission` | `V3ExecutionControl02RecoveryDecision` → `V3ExecutionControl03AttemptReserved` | anchored | execute_v3_direct_runtime_kernel_core_resident<br/><small>routecodex-v3-runtime/src/kernel/v3_direct_core.rs</small> | V3AttemptBudget::admit_transport_attempt<br/><small>routecodex-v3-runtime/src/execution_control.rs</small> | `v3.execution_attempt_budget_store` |
| `v3-execution-control-attempt-stream` | `V3ExecutionControl03AttemptReserved` → `V3ExecutionControl04AttemptInFlight` | anchored | collect_direct_sse_attempt<br/><small>routecodex-v3-runtime/src/kernel/direct_runtime_helpers_stream.rs</small> | V3CommittedClientSseBuilder::push<br/><small>routecodex-v3-runtime/src/execution_control.rs</small> | `v3.execution_attempt_budget_store` |
| `v3-execution-control-terminal-read` | `V3ExecutionControl04AttemptInFlight` → `V3ExecutionControl05AttemptSealed` | anchored | V3RuntimeStreamObservation::has_semantic_terminal<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_relay_types.rs</small> | V3RuntimeStreamObservation::semantic_terminal<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_relay_types.rs</small> | `v3.execution_stream_control_diagnostics_split` |
| `v3-execution-control-success-receipt` | `V3ExecutionControl05AttemptSealed` → `V3ExecutionControl06SuccessCommitted` | anchored | execute_v3_direct_runtime_kernel_core_resident<br/><small>routecodex-v3-runtime/src/kernel/v3_direct_core.rs</small> | V3AttemptSuccessReceipt::from_sealed_sse_attempt<br/><small>routecodex-v3-runtime/src/execution_control.rs</small> | `v3.execution_attempt_success_receipt` |
| `v3-execution-control-health-persistence` | `V3ExecutionControl06SuccessCommitted` → `V3ExecutionControl07PersistenceQueued` | anchored | persist_cooldown_state<br/><small>routecodex-v3-provider-responses/src/health/persistence.rs</small> | V3ProviderHealthPersistenceTicket::enqueue<br/><small>routecodex-v3-provider-responses/src/health/persistence.rs</small> | `v3.provider_health_persistence_isolation` |
| `v3-execution-control-observability-persistence` | `V3ExecutionControl06SuccessCommitted` → `V3ExecutionControl07PersistenceQueued` | anchored | V3WebuiObservability::record_observed<br/><small>routecodex-v3-server/src/webui_observability/persistence.rs</small> | V3WebuiObservabilityPersistenceWriter::enqueue<br/><small>routecodex-v3-server/src/webui_observability/persistence.rs</small> | `v3.observability_persistence_isolation` |
| `v3-observability-provider-usage-persist` | `V3ExecutionControl07PersistenceQueued` → `V3ProviderUsagePersistenceDisposition` | anchored | V3WebuiObservability::persist_usage_then_detail<br/><small>routecodex-v3-server/src/webui_observability/persistence.rs</small> | V3ProviderUsagePersistenceStore::persist_row_before_detail<br/><small>routecodex-v3-debug/src/observability_store.rs</small> | `v3.observability_persistence_isolation` |
| `v3-observability-provider-usage-terminal-close` | `V3ProviderUsagePersistenceDisposition` → `V3ObservabilityWriterTerminalOwned` | anchored | V3ServerAggregateHandle::close_runtime_persistence<br/><small>routecodex-v3-server/src/lib.rs</small> | V3WebuiObservability::close_persistence_async<br/><small>routecodex-v3-server/src/webui_observability/persistence.rs</small> | `v3.observability_persistence_isolation` |
| `v3-observability-provider-usage-writer-shutdown` | `V3ObservabilityWriterTerminalOwned` → `V3ObservabilityWriterShutdownReceived` | anchored | V3WebuiObservabilityPersistenceWriter::finish_close<br/><small>routecodex-v3-server/src/webui_observability/persistence.rs</small> | run_v3_webui_observability_persistence_writer<br/><small>routecodex-v3-server/src/webui_observability/persistence.rs</small> | `v3.observability_persistence_isolation` |
| `v3-observability-provider-usage-generation-close` | `V3ObservabilityWriterShutdownReceived` → `V3ObservabilityGenerationClosed` | anchored | run_v3_webui_observability_persistence_writer<br/><small>routecodex-v3-server/src/webui_observability/persistence.rs</small> | V3ProviderUsagePersistenceStore::close_generation<br/><small>routecodex-v3-debug/src/observability_store.rs</small> | `v3.observability_persistence_isolation` |

## v3.memory_raw_capture

Typed config enables optional Responses request guidance; Direct registered response hooks and Relay Resp03 strip declared memory units before client commit, then publish valid entries as new AppSDK-compatible L3 Markdown.

Owner feature: `v3.memory_raw_capture`

```mermaid
flowchart TD
  subgraph c_85_v3_memory_raw_capture_m_routecodex_v3_agent_memory["routecodex-v3-agent-memory"]
    c_85_v3_memory_raw_capture_1["routecodex-v3-agent-memory<br/>inject_memory_raw_capture_guidance<br/><small>routecodex-v3-agent-memory/src/lib.rs</small>"]
    c_85_v3_memory_raw_capture_4["routecodex-v3-agent-memory<br/>capture_responses_json<br/><small>routecodex-v3-agent-memory/src/lib.rs</small>"]
  end
  subgraph c_85_v3_memory_raw_capture_m_v3_runtime["v3-runtime"]
    c_85_v3_memory_raw_capture_0["v3-runtime<br/>responses_direct_request_projection_hook_with_key_catalog<br/><small>routecodex-v3-runtime/src/hooks.rs</small>"]
    c_85_v3_memory_raw_capture_3["v3-runtime<br/>apply_v3_direct_response_projection_hooks<br/><small>routecodex-v3-runtime/src/direct_response_hooks.rs</small>"]
    c_85_v3_memory_raw_capture_6["v3-runtime<br/>execute_v3_direct_runtime_kernel_core_resident<br/><small>routecodex-v3-runtime/src/kernel/v3_direct_core.rs</small>"]
    c_85_v3_memory_raw_capture_7["v3-runtime<br/>seal_direct_sse_attempt<br/><small>routecodex-v3-runtime/src/kernel/direct_runtime_helpers_stream.rs</small>"]
  end
  subgraph c_85_v3_memory_raw_capture_m_v3_runtime__hub_v1["v3-runtime::hub_v1"]
    c_85_v3_memory_raw_capture_2["v3-runtime::hub_v1<br/>V3HubRelayRequestHooks::run_from_normalized_with_events<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_request.rs</small>"]
    c_85_v3_memory_raw_capture_5["v3-runtime::hub_v1<br/>govern_v3_hub_relay_response<br/><small>routecodex-v3-runtime/src/hub_v1/resp_chat_process_03_governed.rs</small>"]
  end
  c_85_v3_memory_raw_capture_0 -->|v3-memory-raw-capture-direct-req04<br/>V3ResponsesDirect11Policy → V3Provider12ResponsesWirePayload| c_85_v3_memory_raw_capture_1
  c_85_v3_memory_raw_capture_2 -->|v3-memory-raw-capture-relay-req04<br/>V3HubReqInbound02Normalized → V3HubReqChatProcess04Governed| c_85_v3_memory_raw_capture_1
  c_85_v3_memory_raw_capture_3 -->|v3-memory-raw-capture-direct-resp03<br/>V3ProviderResp14Raw → V3DirectResp14ProviderProjectionPrepared| c_85_v3_memory_raw_capture_4
  c_85_v3_memory_raw_capture_5 -->|v3-memory-raw-capture-relay-resp03<br/>V3HubRespInbound02Normalized → V3HubRespChatProcess03Governed| c_85_v3_memory_raw_capture_4
  c_85_v3_memory_raw_capture_6 -->|v3-direct-sse-full-attempt-terminal-commit<br/>V3DirectResp14ProviderProjectionPrepared → V3DirectSseAccept03ProjectedClientFrame| c_85_v3_memory_raw_capture_7
```

| Step | Node edge | Status | Caller | Callee | Owner |
| --- | --- | --- | --- | --- | --- |
| `v3-memory-raw-capture-direct-req04` | `V3ResponsesDirect11Policy` → `V3Provider12ResponsesWirePayload` | anchored | responses_direct_request_projection_hook_with_key_catalog<br/><small>routecodex-v3-runtime/src/hooks.rs</small> | inject_memory_raw_capture_guidance<br/><small>routecodex-v3-agent-memory/src/lib.rs</small> | `v3.memory_raw_capture` |
| `v3-memory-raw-capture-relay-req04` | `V3HubReqInbound02Normalized` → `V3HubReqChatProcess04Governed` | anchored | V3HubRelayRequestHooks::run_from_normalized_with_events<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_request.rs</small> | inject_memory_raw_capture_guidance<br/><small>routecodex-v3-agent-memory/src/lib.rs</small> | `v3.memory_raw_capture` |
| `v3-memory-raw-capture-direct-resp03` | `V3ProviderResp14Raw` → `V3DirectResp14ProviderProjectionPrepared` | anchored | apply_v3_direct_response_projection_hooks<br/><small>routecodex-v3-runtime/src/direct_response_hooks.rs</small> | capture_responses_json<br/><small>routecodex-v3-agent-memory/src/lib.rs</small> | `v3.memory_raw_capture` |
| `v3-memory-raw-capture-relay-resp03` | `V3HubRespInbound02Normalized` → `V3HubRespChatProcess03Governed` | anchored | govern_v3_hub_relay_response<br/><small>routecodex-v3-runtime/src/hub_v1/resp_chat_process_03_governed.rs</small> | capture_responses_json<br/><small>routecodex-v3-agent-memory/src/lib.rs</small> | `v3.memory_raw_capture` |
| `v3-direct-sse-full-attempt-terminal-commit` | `V3DirectResp14ProviderProjectionPrepared` → `V3DirectSseAccept03ProjectedClientFrame` | anchored | execute_v3_direct_runtime_kernel_core_resident<br/><small>routecodex-v3-runtime/src/kernel/v3_direct_core.rs</small> | seal_direct_sse_attempt<br/><small>routecodex-v3-runtime/src/kernel/direct_runtime_helpers_stream.rs</small> | `v3.responses_direct_full_attempt_commit` |

## v3.operation_runner.dagpipe.request

Existing DAGpipe request graph; one source client JSON and one exit transport request. The runtime compiles the complete request graph and its canonical node slices once into an immutable OnceLock bundle, then binds one invocation-scoped operator at Runtime.run time. The nine accepted request stages execute through that compiled bundle. RuntimeRequestGraphEntry creates immutable request_origin_kind for each request graph invocation before it starts; only normalize reads it. A refill is a new execution through this same request mainline; the static DAG has no back-edge. Typed request lifecycle ownership preserves request_inverse_context and explicit_history_pairing across retry and servertool re-entry until RuntimeRequestFinalizer; normalize initializes inverse context only for client origin and never rebuilds it from the continuation payload.

Owner feature: `v3.unified_operation_runner_design`
Manifest: `docs/architecture/dagpipe/v3.operation_runner.request.graph.json`

```mermaid
flowchart TD
  subgraph c_86_v3_operation_runner_dagpipe_request_m_v3_runtime["v3-runtime"]
    c_86_v3_operation_runner_dagpipe_request_0["v3-runtime<br/>run_v3_relay_request_ingress<br/><small>routecodex-v3-runtime/src/operation_runner/request_ingress.rs</small>"]
    c_86_v3_operation_runner_dagpipe_request_2["v3-runtime<br/>resolve_request_target<br/><small>routecodex-v3-runtime/src/operation_runner/resolve_target.rs</small>"]
    c_86_v3_operation_runner_dagpipe_request_4["v3-runtime<br/>run_v3_plan_execution_operator_with_probes_active_keys<br/><small>routecodex-v3-runtime/src/operation_runner/plan_execution.rs</small>"]
  end
  subgraph c_86_v3_operation_runner_dagpipe_request_m_v3_runtime__hub_v1["v3-runtime::hub_v1"]
    c_86_v3_operation_runner_dagpipe_request_1["v3-runtime::hub_v1<br/>build_v3_hub_req_inbound_02_result_from_v3_hub_req_inbound_01<br/><small>routecodex-v3-runtime/src/hub_v1/req_inbound_02_normalized.rs</small>"]
    c_86_v3_operation_runner_dagpipe_request_3["v3-runtime::hub_v1<br/>execute_v3_relay_runtime_core<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_runtime_core.rs</small>"]
    c_86_v3_operation_runner_dagpipe_request_5["v3-runtime::hub_v1<br/>plan_and_govern_relay_request<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_request.rs</small>"]
    c_86_v3_operation_runner_dagpipe_request_6["v3-runtime::hub_v1<br/>run_v3_relay_request_outbound_graph<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_runtime_core.rs</small>"]
    c_86_v3_operation_runner_dagpipe_request_7["v3-runtime::hub_v1<br/>project_relay_provider_request<br/><small>routecodex-v3-runtime/src/hub_v1/req_outbound_07_provider_semantic.rs</small>"]
    c_86_v3_operation_runner_dagpipe_request_8["v3-runtime::hub_v1<br/>adjust_relay_provider_request<br/><small>routecodex-v3-runtime/src/hub_v1/provider_req_compat_06_provider_compat.rs</small>"]
    c_86_v3_operation_runner_dagpipe_request_9["v3-runtime::hub_v1<br/>encode_relay_provider_wire<br/><small>routecodex-v3-runtime/src/hub_v1/provider_req_outbound_08_wire_payload.rs</small>"]
    c_86_v3_operation_runner_dagpipe_request_10["v3-runtime::hub_v1<br/>construct_provider_transport_request<br/><small>routecodex-v3-runtime/src/hub_v1/provider_compat_shared.rs</small>"]
  end
  c_86_v3_operation_runner_dagpipe_request_0 -->|v3-op-runner-req-01<br/>V3OperationRunnerCaptureClientJson → V3OperationRunnerNormalizeRequest| c_86_v3_operation_runner_dagpipe_request_1
  c_86_v3_operation_runner_dagpipe_request_0 -->|v3-op-runner-req-02<br/>V3OperationRunnerNormalizeRequest → V3OperationRunnerResolveTarget| c_86_v3_operation_runner_dagpipe_request_2
  c_86_v3_operation_runner_dagpipe_request_3 -->|v3-op-runner-req-shared-resolve-01<br/>V3RelayRuntimeCore → V3OperationRunnerResolveTarget| c_86_v3_operation_runner_dagpipe_request_0
  c_86_v3_operation_runner_dagpipe_request_3 -->|v3-op-runner-req-shared-plan-01<br/>V3RelayRuntimeCore → V3OperationRunnerPlanExecution| c_86_v3_operation_runner_dagpipe_request_4
  c_86_v3_operation_runner_dagpipe_request_3 -->|v3-op-runner-req-anthropic-resolve-01<br/>V3AnthropicRelayRuntime → V3OperationRunnerResolveTarget| c_86_v3_operation_runner_dagpipe_request_0
  c_86_v3_operation_runner_dagpipe_request_3 -->|v3-op-runner-req-anthropic-plan-01<br/>V3AnthropicRelayRuntime → V3OperationRunnerPlanExecution| c_86_v3_operation_runner_dagpipe_request_4
  c_86_v3_operation_runner_dagpipe_request_3 -->|v3-op-runner-req-03<br/>V3OperationRunnerResolveTarget → V3OperationRunnerPlanExecution| c_86_v3_operation_runner_dagpipe_request_4
  c_86_v3_operation_runner_dagpipe_request_3 -->|v3-op-runner-req-04<br/>V3OperationRunnerPlanExecution → V3OperationRunnerGovernChatRequest| c_86_v3_operation_runner_dagpipe_request_5
  c_86_v3_operation_runner_dagpipe_request_6 -->|v3-op-runner-req-05<br/>V3OperationRunnerGovernChatRequest → V3OperationRunnerProjectProviderSemantic| c_86_v3_operation_runner_dagpipe_request_7
  c_86_v3_operation_runner_dagpipe_request_6 -->|v3-op-runner-req-06<br/>V3OperationRunnerProjectProviderSemantic → V3OperationRunnerCompatRequest| c_86_v3_operation_runner_dagpipe_request_8
  c_86_v3_operation_runner_dagpipe_request_6 -->|v3-op-runner-req-07<br/>V3OperationRunnerCompatRequest → V3OperationRunnerEncodeWire| c_86_v3_operation_runner_dagpipe_request_9
  c_86_v3_operation_runner_dagpipe_request_6 -->|v3-op-runner-req-08<br/>V3OperationRunnerEncodeWire → V3OperationRunnerConstructTransport| c_86_v3_operation_runner_dagpipe_request_10
```

| Step | Node edge | Status | Caller | Callee | Owner |
| --- | --- | --- | --- | --- | --- |
| `v3-op-runner-req-01` | `V3OperationRunnerCaptureClientJson` → `V3OperationRunnerNormalizeRequest` | runtime_bound | run_v3_relay_request_ingress<br/><small>routecodex-v3-runtime/src/operation_runner/request_ingress.rs</small> | build_v3_hub_req_inbound_02_result_from_v3_hub_req_inbound_01<br/><small>routecodex-v3-runtime/src/hub_v1/req_inbound_02_normalized.rs</small> | `v3.unified_operation_runner_design` |
| `v3-op-runner-req-02` | `V3OperationRunnerNormalizeRequest` → `V3OperationRunnerResolveTarget` | runtime_bound | run_v3_relay_request_ingress<br/><small>routecodex-v3-runtime/src/operation_runner/request_ingress.rs</small> | resolve_request_target<br/><small>routecodex-v3-runtime/src/operation_runner/resolve_target.rs</small> | `v3.unified_operation_runner_design` |
| `v3-op-runner-req-shared-resolve-01` | `V3RelayRuntimeCore` → `V3OperationRunnerResolveTarget` | runtime_bound | execute_v3_relay_runtime_core<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_runtime_core.rs</small> | run_v3_relay_request_ingress<br/><small>routecodex-v3-runtime/src/operation_runner/request_ingress.rs</small> | `v3.unified_operation_runner_design` |
| `v3-op-runner-req-shared-plan-01` | `V3RelayRuntimeCore` → `V3OperationRunnerPlanExecution` | runtime_bound | execute_v3_relay_runtime_core<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_runtime_core.rs</small> | run_v3_plan_execution_operator_with_probes_active_keys<br/><small>routecodex-v3-runtime/src/operation_runner/plan_execution.rs</small> | `v3.unified_operation_runner_design` |
| `v3-op-runner-req-anthropic-resolve-01` | `V3AnthropicRelayRuntime` → `V3OperationRunnerResolveTarget` | runtime_bound | execute_v3_relay_runtime_core<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_runtime_core.rs</small> | run_v3_relay_request_ingress<br/><small>routecodex-v3-runtime/src/operation_runner/request_ingress.rs</small> | `v3.unified_operation_runner_design` |
| `v3-op-runner-req-anthropic-plan-01` | `V3AnthropicRelayRuntime` → `V3OperationRunnerPlanExecution` | runtime_bound | execute_v3_relay_runtime_core<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_runtime_core.rs</small> | run_v3_plan_execution_operator_with_probes_active_keys<br/><small>routecodex-v3-runtime/src/operation_runner/plan_execution.rs</small> | `v3.unified_operation_runner_design` |
| `v3-op-runner-req-03` | `V3OperationRunnerResolveTarget` → `V3OperationRunnerPlanExecution` | runtime_bound | execute_v3_relay_runtime_core<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_runtime_core.rs</small> | run_v3_plan_execution_operator_with_probes_active_keys<br/><small>routecodex-v3-runtime/src/operation_runner/plan_execution.rs</small> | `v3.unified_operation_runner_design` |
| `v3-op-runner-req-04` | `V3OperationRunnerPlanExecution` → `V3OperationRunnerGovernChatRequest` | runtime_bound | execute_v3_relay_runtime_core<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_runtime_core.rs</small> | plan_and_govern_relay_request<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_request.rs</small> | `v3.unified_operation_runner_design` |
| `v3-op-runner-req-05` | `V3OperationRunnerGovernChatRequest` → `V3OperationRunnerProjectProviderSemantic` | runtime_bound | run_v3_relay_request_outbound_graph<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_runtime_core.rs</small> | project_relay_provider_request<br/><small>routecodex-v3-runtime/src/hub_v1/req_outbound_07_provider_semantic.rs</small> | `v3.unified_operation_runner_design` |
| `v3-op-runner-req-06` | `V3OperationRunnerProjectProviderSemantic` → `V3OperationRunnerCompatRequest` | runtime_bound | run_v3_relay_request_outbound_graph<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_runtime_core.rs</small> | adjust_relay_provider_request<br/><small>routecodex-v3-runtime/src/hub_v1/provider_req_compat_06_provider_compat.rs</small> | `v3.unified_operation_runner_design` |
| `v3-op-runner-req-07` | `V3OperationRunnerCompatRequest` → `V3OperationRunnerEncodeWire` | runtime_bound | run_v3_relay_request_outbound_graph<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_runtime_core.rs</small> | encode_relay_provider_wire<br/><small>routecodex-v3-runtime/src/hub_v1/provider_req_outbound_08_wire_payload.rs</small> | `v3.unified_operation_runner_design` |
| `v3-op-runner-req-08` | `V3OperationRunnerEncodeWire` → `V3OperationRunnerConstructTransport` | runtime_bound | run_v3_relay_request_outbound_graph<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_runtime_core.rs</small> | construct_provider_transport_request<br/><small>routecodex-v3-runtime/src/hub_v1/provider_compat_shared.rs</small> | `v3.unified_operation_runner_design` |

## v3.operation_runner.dagpipe.response

Relay JSON runs the complete response graph, with already normalized Anthropic output entering at governance. Relay SSE codecs use the shared Frame slice. Direct native JSON and SSE consume the shared Frame output after declared response hooks and before accepting the attempt.

Owner feature: `v3.unified_operation_runner_design`
Manifest: `docs/architecture/dagpipe/v3.operation_runner.response.graph.json`

```mermaid
flowchart TD
  subgraph c_87_v3_operation_runner_dagpipe_response_m_v3_runtime["v3-runtime"]
    c_87_v3_operation_runner_dagpipe_response_6["v3-runtime<br/>run_precompiled_response_graph<br/><small>routecodex-v3-runtime/src/operation_runner/precompiled.rs</small>"]
    c_87_v3_operation_runner_dagpipe_response_7["v3-runtime<br/>run_direct_sse_response_frame<br/><small>routecodex-v3-runtime/src/kernel/direct_runtime_helpers_stream.rs</small>"]
    c_87_v3_operation_runner_dagpipe_response_8["v3-runtime<br/>ResponseStage::run<br/><small>routecodex-v3-runtime/src/operation_runner/response.rs</small>"]
    c_87_v3_operation_runner_dagpipe_response_11["v3-runtime<br/>execute_v3_responses_direct_runtime_kernel_core_resident<br/><small>routecodex-v3-runtime/src/kernel.rs</small>"]
    c_87_v3_operation_runner_dagpipe_response_12["v3-runtime<br/>prepare_direct_json_response_frame<br/><small>routecodex-v3-runtime/src/kernel/v3_direct_core.rs</small>"]
    c_87_v3_operation_runner_dagpipe_response_13["v3-runtime<br/>execute_v3_direct_runtime_kernel_core_resident<br/><small>routecodex-v3-runtime/src/kernel/v3_direct_core.rs</small>"]
    c_87_v3_operation_runner_dagpipe_response_16["v3-runtime<br/>execute_v3_responses_direct_runtime_kernel_with_refill<br/><small>routecodex-v3-runtime/src/kernel/direct_kernel_entrypoints.rs</small>"]
    c_87_v3_operation_runner_dagpipe_response_17["v3-runtime<br/>begin_refill_execution<br/><small>routecodex-v3-runtime/src/kernel/direct_kernel_entrypoints.rs</small>"]
  end
  subgraph c_87_v3_operation_runner_dagpipe_response_m_v3_runtime__hub_v1["v3-runtime::hub_v1"]
    c_87_v3_operation_runner_dagpipe_response_0["v3-runtime::hub_v1<br/>normalize_v3_hub_relay_response<br/><small>routecodex-v3-runtime/src/hub_v1/resp_chat_process_03_governed.rs</small>"]
    c_87_v3_operation_runner_dagpipe_response_1["v3-runtime::hub_v1<br/>build_v3_hub_resp_inbound_02_from_provider_resp_compat_02_with_chat_request_and_request_id<br/><small>routecodex-v3-runtime/src/hub_v1/resp_inbound_02_normalized.rs</small>"]
    c_87_v3_operation_runner_dagpipe_response_2["v3-runtime::hub_v1<br/>V3HubRelayResponseHookRegistry::govern<br/><small>routecodex-v3-runtime/src/hub_v1/resp_chat_process_03_governed.rs</small>"]
    c_87_v3_operation_runner_dagpipe_response_3["v3-runtime::hub_v1<br/>govern_v3_hub_relay_response<br/><small>routecodex-v3-runtime/src/hub_v1/resp_chat_process_03_governed.rs</small>"]
    c_87_v3_operation_runner_dagpipe_response_4["v3-runtime::hub_v1<br/>run_json_response_hooks_with_invocation_source<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_relay_json_hooks.rs</small>"]
    c_87_v3_operation_runner_dagpipe_response_5["v3-runtime::hub_v1<br/>run_v3_relay_response_json_graph<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_runtime_core.rs</small>"]
    c_87_v3_operation_runner_dagpipe_response_9["v3-runtime::hub_v1<br/>frame_projected_sse_attempt<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_runtime_core.rs</small>"]
    c_87_v3_operation_runner_dagpipe_response_10["v3-runtime::hub_v1<br/>project_v3_anthropic_client_sse_stream_with_budget<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/anthropic/anthropic_relay_runtime_helpers.rs</small>"]
    c_87_v3_operation_runner_dagpipe_response_14["v3-runtime::hub_v1<br/>execute_v3_responses_relay_runtime<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_relay_runtime.rs</small>"]
    c_87_v3_operation_runner_dagpipe_response_15["v3-runtime::hub_v1<br/>execute_v3_responses_relay_runtime_inner<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_relay_runtime_inner.rs</small>"]
  end
  c_87_v3_operation_runner_dagpipe_response_0 -->|v3-op-runner-resp-01<br/>V3OperationRunnerCompatResponse → V3OperationRunnerNormalizeResponse| c_87_v3_operation_runner_dagpipe_response_1
  c_87_v3_operation_runner_dagpipe_response_2 -->|v3-op-runner-resp-02<br/>V3OperationRunnerNormalizeResponse → V3OperationRunnerGovernResponse| c_87_v3_operation_runner_dagpipe_response_3
  c_87_v3_operation_runner_dagpipe_response_4 -->|v3-op-runner-resp-03<br/>V3OperationRunnerGovernResponse → V3OperationRunnerInverseProjectClient| c_87_v3_operation_runner_dagpipe_response_5
  c_87_v3_operation_runner_dagpipe_response_5 -->|v3-op-runner-resp-04<br/>V3OperationRunnerInverseProjectClient → V3OperationRunnerFrameClient| c_87_v3_operation_runner_dagpipe_response_6
  c_87_v3_operation_runner_dagpipe_response_7 -->|v3-op-runner-direct-sse-frame-01<br/>V3DirectResp14ProviderProjectionPrepared → V3OperationRunnerFrameClient| c_87_v3_operation_runner_dagpipe_response_8
  c_87_v3_operation_runner_dagpipe_response_9 -->|v3-op-runner-relay-sse-frame-01<br/>V3OperationRunnerInverseProjectClient → V3OperationRunnerFrameClient| c_87_v3_operation_runner_dagpipe_response_8
  c_87_v3_operation_runner_dagpipe_response_10 -->|v3-op-runner-anthropic-sse-frame-01<br/>V3OperationRunnerInverseProjectClient → V3OperationRunnerFrameClient| c_87_v3_operation_runner_dagpipe_response_8
  c_87_v3_operation_runner_dagpipe_response_11 -->|v3-op-runner-resp-direct-responses-frame<br/>V3DirectResp14ProviderProjectionPrepared → V3OperationRunnerFrameClient| c_87_v3_operation_runner_dagpipe_response_12
  c_87_v3_operation_runner_dagpipe_response_13 -->|v3-op-runner-resp-direct-generic-frame<br/>V3DirectResp14ProviderProjectionPrepared → V3OperationRunnerFrameClient| c_87_v3_operation_runner_dagpipe_response_12
  c_87_v3_operation_runner_dagpipe_response_14 -->|v3-op-runner-refill-reentry-relay-01<br/>V3OperationRunnerGovernResponse → V3OperationRunnerCaptureClientJson| c_87_v3_operation_runner_dagpipe_response_15
  c_87_v3_operation_runner_dagpipe_response_16 -->|v3-op-runner-refill-reentry-direct-01<br/>V3OperationRunnerGovernResponse → V3OperationRunnerCaptureClientJson| c_87_v3_operation_runner_dagpipe_response_17
```

| Step | Node edge | Status | Caller | Callee | Owner |
| --- | --- | --- | --- | --- | --- |
| `v3-op-runner-resp-01` | `V3OperationRunnerCompatResponse` → `V3OperationRunnerNormalizeResponse` | runtime_bound | normalize_v3_hub_relay_response<br/><small>routecodex-v3-runtime/src/hub_v1/resp_chat_process_03_governed.rs</small> | build_v3_hub_resp_inbound_02_from_provider_resp_compat_02_with_chat_request_and_request_id<br/><small>routecodex-v3-runtime/src/hub_v1/resp_inbound_02_normalized.rs</small> | `v3.unified_operation_runner_design` |
| `v3-op-runner-resp-02` | `V3OperationRunnerNormalizeResponse` → `V3OperationRunnerGovernResponse` | runtime_bound | V3HubRelayResponseHookRegistry::govern<br/><small>routecodex-v3-runtime/src/hub_v1/resp_chat_process_03_governed.rs</small> | govern_v3_hub_relay_response<br/><small>routecodex-v3-runtime/src/hub_v1/resp_chat_process_03_governed.rs</small> | `v3.unified_operation_runner_design` |
| `v3-op-runner-resp-03` | `V3OperationRunnerGovernResponse` → `V3OperationRunnerInverseProjectClient` | runtime_bound | run_json_response_hooks_with_invocation_source<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_relay_json_hooks.rs</small> | run_v3_relay_response_json_graph<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_runtime_core.rs</small> | `v3.unified_operation_runner_design` |
| `v3-op-runner-resp-04` | `V3OperationRunnerInverseProjectClient` → `V3OperationRunnerFrameClient` | runtime_bound | run_v3_relay_response_json_graph<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_runtime_core.rs</small> | run_precompiled_response_graph<br/><small>routecodex-v3-runtime/src/operation_runner/precompiled.rs</small> | `v3.unified_operation_runner_design` |
| `v3-op-runner-direct-sse-frame-01` | `V3DirectResp14ProviderProjectionPrepared` → `V3OperationRunnerFrameClient` | runtime_bound | run_direct_sse_response_frame<br/><small>routecodex-v3-runtime/src/kernel/direct_runtime_helpers_stream.rs</small> | ResponseStage::run<br/><small>routecodex-v3-runtime/src/operation_runner/response.rs</small> | `v3.unified_operation_runner_design` |
| `v3-op-runner-relay-sse-frame-01` | `V3OperationRunnerInverseProjectClient` → `V3OperationRunnerFrameClient` | runtime_bound | frame_projected_sse_attempt<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_runtime_core.rs</small> | ResponseStage::run<br/><small>routecodex-v3-runtime/src/operation_runner/response.rs</small> | `v3.unified_operation_runner_design` |
| `v3-op-runner-anthropic-sse-frame-01` | `V3OperationRunnerInverseProjectClient` → `V3OperationRunnerFrameClient` | runtime_bound | project_v3_anthropic_client_sse_stream_with_budget<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/anthropic/anthropic_relay_runtime_helpers.rs</small> | ResponseStage::run<br/><small>routecodex-v3-runtime/src/operation_runner/response.rs</small> | `v3.unified_operation_runner_design` |
| `v3-op-runner-resp-direct-responses-frame` | `V3DirectResp14ProviderProjectionPrepared` → `V3OperationRunnerFrameClient` | runtime_bound | execute_v3_responses_direct_runtime_kernel_core_resident<br/><small>routecodex-v3-runtime/src/kernel.rs</small> | prepare_direct_json_response_frame<br/><small>routecodex-v3-runtime/src/kernel/v3_direct_core.rs</small> | `v3.unified_operation_runner_design` |
| `v3-op-runner-resp-direct-generic-frame` | `V3DirectResp14ProviderProjectionPrepared` → `V3OperationRunnerFrameClient` | runtime_bound | execute_v3_direct_runtime_kernel_core_resident<br/><small>routecodex-v3-runtime/src/kernel/v3_direct_core.rs</small> | prepare_direct_json_response_frame<br/><small>routecodex-v3-runtime/src/kernel/v3_direct_core.rs</small> | `v3.unified_operation_runner_design` |
| `v3-op-runner-refill-reentry-relay-01` | `V3OperationRunnerGovernResponse` → `V3OperationRunnerCaptureClientJson` | runtime_bound | execute_v3_responses_relay_runtime<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_relay_runtime.rs</small> | execute_v3_responses_relay_runtime_inner<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_relay_runtime_inner.rs</small> | `v3.unified_operation_runner_design` |
| `v3-op-runner-refill-reentry-direct-01` | `V3OperationRunnerGovernResponse` → `V3OperationRunnerCaptureClientJson` | runtime_bound | execute_v3_responses_direct_runtime_kernel_with_refill<br/><small>routecodex-v3-runtime/src/kernel/direct_kernel_entrypoints.rs</small> | begin_refill_execution<br/><small>routecodex-v3-runtime/src/kernel/direct_kernel_entrypoints.rs</small> | `v3.unified_operation_runner_design` |

## v3.operation_runner.dagpipe.error

Direct and Relay execute the Error graph through compiled Err01, Err02–05, and Err06 slices. Health classification and Direct deadline decisions reuse individual Error stages. Runtime consumes Error05 to launch a new attempt after attempt cleanup, and Err06 consumes only terminal decisions. Runtime retains the original HTTP witness and Server owns client protocol projection.

Owner feature: `v3.unified_operation_runner_design`
Manifest: `docs/architecture/dagpipe/v3.operation_runner.error.graph.json`

```mermaid
flowchart TD
  subgraph c_88_v3_operation_runner_dagpipe_error_m_v3_runtime["v3-runtime"]
    c_88_v3_operation_runner_dagpipe_error_0["v3-runtime<br/>project_v3_relay_error_source_with_projection<br/><small>routecodex-v3-runtime/src/provider_failure_runtime_policy.rs</small>"]
    c_88_v3_operation_runner_dagpipe_error_1["v3-runtime<br/>run_v3_error_02_to_05_decision_operators<br/><small>routecodex-v3-runtime/src/operation_runner/error_decision.rs</small>"]
    c_88_v3_operation_runner_dagpipe_error_2["v3-runtime<br/>run_precompiled_error_02_to_05<br/><small>routecodex-v3-runtime/src/operation_runner/precompiled.rs</small>"]
    c_88_v3_operation_runner_dagpipe_error_3["v3-runtime<br/>run_v3_error_06_terminal_projection_operator<br/><small>routecodex-v3-runtime/src/operation_runner/error_decision.rs</small>"]
  end
  c_88_v3_operation_runner_dagpipe_error_0 -->|v3-op-runner-err-01<br/>ErrorErr01SourceRaised → ErrorErr02Classified| c_88_v3_operation_runner_dagpipe_error_1
  c_88_v3_operation_runner_dagpipe_error_1 -->|v3-op-runner-err-02<br/>ErrorErr02Classified → ErrorErr03TargetLocalAction| c_88_v3_operation_runner_dagpipe_error_2
  c_88_v3_operation_runner_dagpipe_error_1 -->|v3-op-runner-err-03<br/>ErrorErr03TargetLocalAction → ErrorErr04TargetExhaustion| c_88_v3_operation_runner_dagpipe_error_2
  c_88_v3_operation_runner_dagpipe_error_1 -->|v3-op-runner-err-04<br/>ErrorErr04TargetExhaustion → ErrorErr05ExecutionDecision| c_88_v3_operation_runner_dagpipe_error_2
  c_88_v3_operation_runner_dagpipe_error_0 -->|v3-op-runner-err-05<br/>ErrorErr05ExecutionDecision → ErrorErr06ClientProjected| c_88_v3_operation_runner_dagpipe_error_3
```

| Step | Node edge | Status | Caller | Callee | Owner |
| --- | --- | --- | --- | --- | --- |
| `v3-op-runner-err-01` | `ErrorErr01SourceRaised` → `ErrorErr02Classified` | runtime_bound | project_v3_relay_error_source_with_projection<br/><small>routecodex-v3-runtime/src/provider_failure_runtime_policy.rs</small> | run_v3_error_02_to_05_decision_operators<br/><small>routecodex-v3-runtime/src/operation_runner/error_decision.rs</small> | `v3.unified_operation_runner_design` |
| `v3-op-runner-err-02` | `ErrorErr02Classified` → `ErrorErr03TargetLocalAction` | runtime_bound | run_v3_error_02_to_05_decision_operators<br/><small>routecodex-v3-runtime/src/operation_runner/error_decision.rs</small> | run_precompiled_error_02_to_05<br/><small>routecodex-v3-runtime/src/operation_runner/precompiled.rs</small> | `v3.unified_operation_runner_design` |
| `v3-op-runner-err-03` | `ErrorErr03TargetLocalAction` → `ErrorErr04TargetExhaustion` | runtime_bound | run_v3_error_02_to_05_decision_operators<br/><small>routecodex-v3-runtime/src/operation_runner/error_decision.rs</small> | run_precompiled_error_02_to_05<br/><small>routecodex-v3-runtime/src/operation_runner/precompiled.rs</small> | `v3.unified_operation_runner_design` |
| `v3-op-runner-err-04` | `ErrorErr04TargetExhaustion` → `ErrorErr05ExecutionDecision` | runtime_bound | run_v3_error_02_to_05_decision_operators<br/><small>routecodex-v3-runtime/src/operation_runner/error_decision.rs</small> | run_precompiled_error_02_to_05<br/><small>routecodex-v3-runtime/src/operation_runner/precompiled.rs</small> | `v3.unified_operation_runner_design` |
| `v3-op-runner-err-05` | `ErrorErr05ExecutionDecision` → `ErrorErr06ClientProjected` | runtime_bound | project_v3_relay_error_source_with_projection<br/><small>routecodex-v3-runtime/src/provider_failure_runtime_policy.rs</small> | run_v3_error_06_terminal_projection_operator<br/><small>routecodex-v3-runtime/src/operation_runner/error_decision.rs</small> | `v3.unified_operation_runner_design` |

## v3.admin.control_plane_admission

The admin control plane provisions its local trust token at process start, mounts the admission middleware on the served router, and admits or rejects one request against that token before any handler runs.

Owner feature: `v3.config_management`

```mermaid
flowchart TD
  subgraph c_89_v3_admin_control_plane_admission_m_routecodex_v3_admin["routecodex-v3-admin"]
    c_89_v3_admin_control_plane_admission_0["routecodex-v3-admin<br/>AppState::new<br/><small>routecodex-v3-admin/src/lib.rs</small>"]
    c_89_v3_admin_control_plane_admission_1["routecodex-v3-admin<br/>AdminToken::load_or_create<br/><small>routecodex-v3-admin/src/auth.rs</small>"]
    c_89_v3_admin_control_plane_admission_2["routecodex-v3-admin<br/>build_router<br/><small>routecodex-v3-admin/src/api/mod.rs</small>"]
    c_89_v3_admin_control_plane_admission_3["routecodex-v3-admin<br/>require_admin<br/><small>routecodex-v3-admin/src/auth.rs</small>"]
    c_89_v3_admin_control_plane_admission_4["routecodex-v3-admin<br/>reject<br/><small>routecodex-v3-admin/src/auth.rs</small>"]
  end
  c_89_v3_admin_control_plane_admission_0 -->|v3-admin-admission-01<br/>V3AdminControlTokenProvisioned → V3AdminRouterMounted| c_89_v3_admin_control_plane_admission_1
  c_89_v3_admin_control_plane_admission_2 -->|v3-admin-admission-02<br/>V3AdminRouterMounted → V3AdminRequestAdmitted| c_89_v3_admin_control_plane_admission_3
  c_89_v3_admin_control_plane_admission_3 -->|v3-admin-admission-03<br/>V3AdminRequestAdmitted → V3AdminAdmissionDecision| c_89_v3_admin_control_plane_admission_4
```

| Step | Node edge | Status | Caller | Callee | Owner |
| --- | --- | --- | --- | --- | --- |
| `v3-admin-admission-01` | `V3AdminControlTokenProvisioned` → `V3AdminRouterMounted` | anchored | AppState::new<br/><small>routecodex-v3-admin/src/lib.rs</small> | AdminToken::load_or_create<br/><small>routecodex-v3-admin/src/auth.rs</small> | `v3.config_management` |
| `v3-admin-admission-02` | `V3AdminRouterMounted` → `V3AdminRequestAdmitted` | anchored | build_router<br/><small>routecodex-v3-admin/src/api/mod.rs</small> | require_admin<br/><small>routecodex-v3-admin/src/auth.rs</small> | `v3.config_management` |
| `v3-admin-admission-03` | `V3AdminRequestAdmitted` → `V3AdminAdmissionDecision` | anchored | require_admin<br/><small>routecodex-v3-admin/src/auth.rs</small> | reject<br/><small>routecodex-v3-admin/src/auth.rs</small> | `v3.config_management` |

## v3.admin.environment_projection

A doctor request builds the derived admin environment projection from the served config, the installed binary, and a live listener probe; the projection is read-only and never becomes runtime truth.

Owner feature: `v3.config_management`

```mermaid
flowchart TD
  subgraph c_90_v3_admin_environment_projection_m_routecodex_v3_admin["routecodex-v3-admin"]
    c_90_v3_admin_environment_projection_0["routecodex-v3-admin<br/>doctor<br/><small>routecodex-v3-admin/src/api/deploy.rs</small>"]
    c_90_v3_admin_environment_projection_1["routecodex-v3-admin<br/>build_doctor<br/><small>routecodex-v3-admin/src/api/deploy.rs</small>"]
    c_90_v3_admin_environment_projection_2["routecodex-v3-admin<br/>build_environment<br/><small>routecodex-v3-admin/src/api/deploy.rs</small>"]
    c_90_v3_admin_environment_projection_3["routecodex-v3-admin<br/>probe_listeners<br/><small>routecodex-v3-admin/src/api/deploy.rs</small>"]
  end
  c_90_v3_admin_environment_projection_0 -->|v3-admin-environment-01<br/>V3AdminDoctorRequest → V3AdminDoctorReport| c_90_v3_admin_environment_projection_1
  c_90_v3_admin_environment_projection_1 -->|v3-admin-environment-02<br/>V3AdminDoctorReport → V3AdminEnvironmentSnapshot| c_90_v3_admin_environment_projection_2
  c_90_v3_admin_environment_projection_2 -->|v3-admin-environment-03<br/>V3AdminEnvironmentSnapshot → V3AdminListenerHealth| c_90_v3_admin_environment_projection_3
```

| Step | Node edge | Status | Caller | Callee | Owner |
| --- | --- | --- | --- | --- | --- |
| `v3-admin-environment-01` | `V3AdminDoctorRequest` → `V3AdminDoctorReport` | anchored | doctor<br/><small>routecodex-v3-admin/src/api/deploy.rs</small> | build_doctor<br/><small>routecodex-v3-admin/src/api/deploy.rs</small> | `v3.config_management` |
| `v3-admin-environment-02` | `V3AdminDoctorReport` → `V3AdminEnvironmentSnapshot` | anchored | build_doctor<br/><small>routecodex-v3-admin/src/api/deploy.rs</small> | build_environment<br/><small>routecodex-v3-admin/src/api/deploy.rs</small> | `v3.config_management` |
| `v3-admin-environment-03` | `V3AdminEnvironmentSnapshot` → `V3AdminListenerHealth` | anchored | build_environment<br/><small>routecodex-v3-admin/src/api/deploy.rs</small> | probe_listeners<br/><small>routecodex-v3-admin/src/api/deploy.rs</small> | `v3.config_management` |

## v3.admin.provider_candidate_probe

An unsaved provider candidate is spawned into an SSE probe run that executes one typed stage and projects redacted probe evidence; the candidate itself is never persisted by this path.

Owner feature: `v3.config_management`

```mermaid
flowchart TD
  subgraph c_91_v3_admin_provider_candidate_probe_m_routecodex_v3_admin["routecodex-v3-admin"]
    c_91_v3_admin_provider_candidate_probe_0["routecodex-v3-admin<br/>probe_candidate<br/><small>routecodex-v3-admin/src/provider_probe.rs</small>"]
    c_91_v3_admin_provider_candidate_probe_1["routecodex-v3-admin<br/>start_probe<br/><small>routecodex-v3-admin/src/provider_probe.rs</small>"]
    c_91_v3_admin_provider_candidate_probe_2["routecodex-v3-admin<br/>run_probe<br/><small>routecodex-v3-admin/src/provider_probe.rs</small>"]
    c_91_v3_admin_provider_candidate_probe_3["routecodex-v3-admin<br/>execute_stage<br/><small>routecodex-v3-admin/src/provider_probe.rs</small>"]
  end
  c_91_v3_admin_provider_candidate_probe_0 -->|v3-admin-probe-01<br/>V3AdminProbeCandidate → V3AdminProbeStream| c_91_v3_admin_provider_candidate_probe_1
  c_91_v3_admin_provider_candidate_probe_1 -->|v3-admin-probe-02<br/>V3AdminProbeStream → V3AdminProbeRun| c_91_v3_admin_provider_candidate_probe_2
  c_91_v3_admin_provider_candidate_probe_2 -->|v3-admin-probe-03<br/>V3AdminProbeRun → V3AdminProbeEvidence| c_91_v3_admin_provider_candidate_probe_3
```

| Step | Node edge | Status | Caller | Callee | Owner |
| --- | --- | --- | --- | --- | --- |
| `v3-admin-probe-01` | `V3AdminProbeCandidate` → `V3AdminProbeStream` | anchored | probe_candidate<br/><small>routecodex-v3-admin/src/provider_probe.rs</small> | start_probe<br/><small>routecodex-v3-admin/src/provider_probe.rs</small> | `v3.config_management` |
| `v3-admin-probe-02` | `V3AdminProbeStream` → `V3AdminProbeRun` | anchored | start_probe<br/><small>routecodex-v3-admin/src/provider_probe.rs</small> | run_probe<br/><small>routecodex-v3-admin/src/provider_probe.rs</small> | `v3.config_management` |
| `v3-admin-probe-03` | `V3AdminProbeRun` → `V3AdminProbeEvidence` | anchored | run_probe<br/><small>routecodex-v3-admin/src/provider_probe.rs</small> | execute_stage<br/><small>routecodex-v3-admin/src/provider_probe.rs</small> | `v3.config_management` |

## v3.admin.provider_authoring_write

A provider create request identifies the candidate and writes it through the config-core authoring path with backup and revision; the admin never fabricates the provider directory file itself.

Owner feature: `v3.config_management`

```mermaid
flowchart TD
  subgraph c_92_v3_admin_provider_authoring_write_m_routecodex_v3_admin["routecodex-v3-admin"]
    c_92_v3_admin_provider_authoring_write_0["routecodex-v3-admin<br/>create_provider<br/><small>routecodex-v3-admin/src/provider_onboarding.rs</small>"]
    c_92_v3_admin_provider_authoring_write_1["routecodex-v3-admin<br/>candidate_id<br/><small>routecodex-v3-admin/src/provider_onboarding.rs</small>"]
    c_92_v3_admin_provider_authoring_write_2["routecodex-v3-admin<br/>write_provider<br/><small>routecodex-v3-admin/src/provider_onboarding.rs</small>"]
  end
  c_92_v3_admin_provider_authoring_write_0 -->|v3-admin-authoring-01<br/>V3AdminProviderCandidateRequest → V3AdminProviderCandidateIdentified| c_92_v3_admin_provider_authoring_write_1
  c_92_v3_admin_provider_authoring_write_0 -->|v3-admin-authoring-02<br/>V3AdminProviderCandidateIdentified → V3AdminProviderDirectoryAuthoring| c_92_v3_admin_provider_authoring_write_2
```

| Step | Node edge | Status | Caller | Callee | Owner |
| --- | --- | --- | --- | --- | --- |
| `v3-admin-authoring-01` | `V3AdminProviderCandidateRequest` → `V3AdminProviderCandidateIdentified` | anchored | create_provider<br/><small>routecodex-v3-admin/src/provider_onboarding.rs</small> | candidate_id<br/><small>routecodex-v3-admin/src/provider_onboarding.rs</small> | `v3.config_management` |
| `v3-admin-authoring-02` | `V3AdminProviderCandidateIdentified` → `V3AdminProviderDirectoryAuthoring` | anchored | create_provider<br/><small>routecodex-v3-admin/src/provider_onboarding.rs</small> | write_provider<br/><small>routecodex-v3-admin/src/provider_onboarding.rs</small> | `v3.config_management` |

## v3.admin.provider_patrol_plan_authoring

An operator patrol plan is validated and atomically stored; an invalid plan leaves the persisted plan file untouched.

Owner feature: `v3.config_management`

```mermaid
flowchart TD
  subgraph c_93_v3_admin_provider_patrol_plan_authoring_m_routecodex_v3_admin["routecodex-v3-admin"]
    c_93_v3_admin_provider_patrol_plan_authoring_0["routecodex-v3-admin<br/>put_plan<br/><small>routecodex-v3-admin/src/provider_patrol.rs</small>"]
    c_93_v3_admin_provider_patrol_plan_authoring_1["routecodex-v3-admin<br/>PatrolRuntime::set_plan<br/><small>routecodex-v3-admin/src/provider_patrol.rs</small>"]
    c_93_v3_admin_provider_patrol_plan_authoring_2["routecodex-v3-admin<br/>validate_plan<br/><small>routecodex-v3-admin/src/provider_patrol.rs</small>"]
  end
  c_93_v3_admin_provider_patrol_plan_authoring_0 -->|v3-admin-patrol-plan-01<br/>V3AdminPatrolPlanRequest → V3AdminPatrolPlanStored| c_93_v3_admin_provider_patrol_plan_authoring_1
  c_93_v3_admin_provider_patrol_plan_authoring_1 -->|v3-admin-patrol-plan-02<br/>V3AdminPatrolPlanStored → V3AdminPatrolPlanValidated| c_93_v3_admin_provider_patrol_plan_authoring_2
```

| Step | Node edge | Status | Caller | Callee | Owner |
| --- | --- | --- | --- | --- | --- |
| `v3-admin-patrol-plan-01` | `V3AdminPatrolPlanRequest` → `V3AdminPatrolPlanStored` | anchored | put_plan<br/><small>routecodex-v3-admin/src/provider_patrol.rs</small> | PatrolRuntime::set_plan<br/><small>routecodex-v3-admin/src/provider_patrol.rs</small> | `v3.config_management` |
| `v3-admin-patrol-plan-02` | `V3AdminPatrolPlanStored` → `V3AdminPatrolPlanValidated` | anchored | PatrolRuntime::set_plan<br/><small>routecodex-v3-admin/src/provider_patrol.rs</small> | validate_plan<br/><small>routecodex-v3-admin/src/provider_patrol.rs</small> | `v3.config_management` |

## v3.admin.provider_patrol_run

The advisory patrol tick loop selects due plans, runs each plan through the shared probe stage implementation, and appends diagnostic results without mutating runtime provider health.

Owner feature: `v3.config_management`

```mermaid
flowchart TD
  subgraph c_94_v3_admin_provider_patrol_run_m_routecodex_v3_admin["routecodex-v3-admin"]
    c_94_v3_admin_provider_patrol_run_0["routecodex-v3-admin<br/>spawn_patrol_loop<br/><small>routecodex-v3-admin/src/provider_patrol.rs</small>"]
    c_94_v3_admin_provider_patrol_run_1["routecodex-v3-admin<br/>PatrolRuntime::run_due<br/><small>routecodex-v3-admin/src/provider_patrol.rs</small>"]
    c_94_v3_admin_provider_patrol_run_2["routecodex-v3-admin<br/>PatrolRuntime::run<br/><small>routecodex-v3-admin/src/provider_patrol.rs</small>"]
    c_94_v3_admin_provider_patrol_run_3["routecodex-v3-admin<br/>execute_stages<br/><small>routecodex-v3-admin/src/provider_probe.rs</small>"]
    c_94_v3_admin_provider_patrol_run_4["routecodex-v3-admin<br/>execute_stage<br/><small>routecodex-v3-admin/src/provider_probe.rs</small>"]
  end
  c_94_v3_admin_provider_patrol_run_0 -->|v3-admin-patrol-run-01<br/>V3AdminPatrolLoop → V3AdminPatrolDueBatch| c_94_v3_admin_provider_patrol_run_1
  c_94_v3_admin_provider_patrol_run_1 -->|v3-admin-patrol-run-02<br/>V3AdminPatrolDueBatch → V3AdminPatrolResult| c_94_v3_admin_provider_patrol_run_2
  c_94_v3_admin_provider_patrol_run_2 -->|v3-admin-patrol-run-03<br/>V3AdminPatrolResult → V3AdminPatrolStageEvidence| c_94_v3_admin_provider_patrol_run_3
  c_94_v3_admin_provider_patrol_run_3 -->|v3-admin-patrol-run-04<br/>V3AdminPatrolStageEvidence → V3AdminPatrolStageReport| c_94_v3_admin_provider_patrol_run_4
```

| Step | Node edge | Status | Caller | Callee | Owner |
| --- | --- | --- | --- | --- | --- |
| `v3-admin-patrol-run-01` | `V3AdminPatrolLoop` → `V3AdminPatrolDueBatch` | anchored | spawn_patrol_loop<br/><small>routecodex-v3-admin/src/provider_patrol.rs</small> | PatrolRuntime::run_due<br/><small>routecodex-v3-admin/src/provider_patrol.rs</small> | `v3.config_management` |
| `v3-admin-patrol-run-02` | `V3AdminPatrolDueBatch` → `V3AdminPatrolResult` | anchored | PatrolRuntime::run_due<br/><small>routecodex-v3-admin/src/provider_patrol.rs</small> | PatrolRuntime::run<br/><small>routecodex-v3-admin/src/provider_patrol.rs</small> | `v3.config_management` |
| `v3-admin-patrol-run-03` | `V3AdminPatrolResult` → `V3AdminPatrolStageEvidence` | anchored | PatrolRuntime::run<br/><small>routecodex-v3-admin/src/provider_patrol.rs</small> | execute_stages<br/><small>routecodex-v3-admin/src/provider_probe.rs</small> | `v3.config_management` |
| `v3-admin-patrol-run-04` | `V3AdminPatrolStageEvidence` → `V3AdminPatrolStageReport` | anchored | execute_stages<br/><small>routecodex-v3-admin/src/provider_probe.rs</small> | execute_stage<br/><small>routecodex-v3-admin/src/provider_probe.rs</small> | `v3.config_management` |

## v3.provider_response_error_policy_closeout

A complete provider attempt with no deliverable business content becomes an internal typed 502 in the existing Error chain before client commit. Relay SSE, Relay JSON, Direct JSON, and Direct SSE call the shared complete-attempt business-content judgment; no client error or empty completion is produced.

Owner feature: `v3.provider_response_error_policy_closeout`

```mermaid
flowchart TD
  subgraph c_95_v3_provider_response_error_policy_closeout_m_v3_runtime["v3-runtime"]
    c_95_v3_provider_response_error_policy_closeout_11["v3-runtime<br/>project_provider_raw_to_client_payload_inner<br/><small>routecodex-v3-runtime/src/shared_parts/mod.rs</small>"]
    c_95_v3_provider_response_error_policy_closeout_12["v3-runtime<br/>collect_direct_sse_attempt_after_terminal_with_hooks<br/><small>routecodex-v3-runtime/src/kernel/direct_runtime_helpers_stream.rs</small>"]
    c_95_v3_provider_response_error_policy_closeout_13["v3-runtime<br/>seal_direct_sse_attempt<br/><small>routecodex-v3-runtime/src/kernel/direct_runtime_helpers_stream.rs</small>"]
    c_95_v3_provider_response_error_policy_closeout_14["v3-runtime<br/>frame_direct_sse_attempt_as_json<br/><small>routecodex-v3-runtime/src/kernel/direct_runtime_helpers_stream.rs</small>"]
    c_95_v3_provider_response_error_policy_closeout_15["v3-runtime<br/>direct_sse_empty_attempt_failure<br/><small>routecodex-v3-runtime/src/kernel/direct_runtime_helpers_stream.rs</small>"]
  end
  subgraph c_95_v3_provider_response_error_policy_closeout_m_v3_runtime__hub_v1["v3-runtime::hub_v1"]
    c_95_v3_provider_response_error_policy_closeout_0["v3-runtime::hub_v1<br/>execute_v3_relay_runtime_core<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_runtime_core.rs</small>"]
    c_95_v3_provider_response_error_policy_closeout_1["v3-runtime::hub_v1<br/>v3_provider_json_attempt_has_deliverable_business_content<br/><small>routecodex-v3-runtime/src/hub_v1/operators/provider_compat/provider_attempt_business_content.rs</small>"]
    c_95_v3_provider_response_error_policy_closeout_2["v3-runtime::hub_v1<br/>observe_v3_provider_sse<br/><small>routecodex-v3-runtime/src/hub_v1/operators/provider_compat/provider_attempt_business_content.rs</small>"]
    c_95_v3_provider_response_error_policy_closeout_3["v3-runtime::hub_v1<br/>V3RuntimeStreamObservation::record_provider_business_content<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_relay_types.rs</small>"]
    c_95_v3_provider_response_error_policy_closeout_4["v3-runtime::hub_v1<br/>V3RuntimeStreamObservation::has_provider_business_content<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_relay_types.rs</small>"]
    c_95_v3_provider_response_error_policy_closeout_5["v3-runtime::hub_v1<br/>run_anthropic_response_graph<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/anthropic/anthropic_relay_runtime/response_closeout.rs</small>"]
    c_95_v3_provider_response_error_policy_closeout_6["v3-runtime::hub_v1<br/>observe_relay_client_sse_usage_chunk<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_runtime_shared.rs</small>"]
    c_95_v3_provider_response_error_policy_closeout_7["v3-runtime::hub_v1<br/>V3RuntimeStreamObservation::record_semantic_terminal<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_relay_types.rs</small>"]
    c_95_v3_provider_response_error_policy_closeout_8["v3-runtime::hub_v1<br/>build_v3_hub_resp_inbound_02_from_provider_stream_events_for_protocol_with_context<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_relay_runtime/provider_stream_materialization.rs</small>"]
    c_95_v3_provider_response_error_policy_closeout_9["v3-runtime::hub_v1<br/>empty_provider_attempt_failure<br/><small>routecodex-v3-runtime/src/hub_v1/operators/provider_compat/provider_attempt_business_content.rs</small>"]
    c_95_v3_provider_response_error_policy_closeout_10["v3-runtime::hub_v1<br/>execute_v3_responses_relay_runtime_inner<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_relay_runtime_inner.rs</small>"]
  end
  c_95_v3_provider_response_error_policy_closeout_0 -->|v3-relay-json-business-admission-01<br/>V3ProviderRespInbound01Raw → V3Error01SourceRaised| c_95_v3_provider_response_error_policy_closeout_1
  c_95_v3_provider_response_error_policy_closeout_2 -->|v3-relay-sse-business-control-01<br/>V3ProviderRespInbound01Raw → V3RuntimeStreamObservation| c_95_v3_provider_response_error_policy_closeout_3
  c_95_v3_provider_response_error_policy_closeout_0 -->|v3-relay-sse-business-admission-01<br/>V3RuntimeStreamObservation → V3Error01SourceRaised| c_95_v3_provider_response_error_policy_closeout_4
  c_95_v3_provider_response_error_policy_closeout_5 -->|v3-anthropic-json-business-admission-01<br/>V3HubRespInbound02Normalized → V3Error01SourceRaised| c_95_v3_provider_response_error_policy_closeout_1
  c_95_v3_provider_response_error_policy_closeout_6 -->|v3-gemini-prompt-filter-terminal-control-01<br/>V3HubRespOutbound05ClientSemantic → V3RuntimeStreamObservation| c_95_v3_provider_response_error_policy_closeout_7
  c_95_v3_provider_response_error_policy_closeout_8 -->|v3-hub-relay-sse-empty-attempt-01<br/>V3ProviderRespInbound01Raw → V3Error01SourceRaised| c_95_v3_provider_response_error_policy_closeout_9
  c_95_v3_provider_response_error_policy_closeout_10 -->|v3-hub-relay-json-empty-attempt-01<br/>V3ProviderRespInbound01Raw → V3Error01SourceRaised| c_95_v3_provider_response_error_policy_closeout_9
  c_95_v3_provider_response_error_policy_closeout_11 -->|v3-direct-json-empty-attempt-01<br/>V3ProviderResp14Raw → V3Error01SourceRaised| c_95_v3_provider_response_error_policy_closeout_1
  c_95_v3_provider_response_error_policy_closeout_12 -->|v3-direct-sse-empty-attempt-01<br/>V3ProviderResp14Raw → V3Error01SourceRaised| c_95_v3_provider_response_error_policy_closeout_13
  c_95_v3_provider_response_error_policy_closeout_14 -->|v3-direct-folded-json-empty-attempt-01<br/>V3ProviderResp14Raw → V3Error01SourceRaised| c_95_v3_provider_response_error_policy_closeout_15
```

| Step | Node edge | Status | Caller | Callee | Owner |
| --- | --- | --- | --- | --- | --- |
| `v3-relay-json-business-admission-01` | `V3ProviderRespInbound01Raw` → `V3Error01SourceRaised` | anchored | execute_v3_relay_runtime_core<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_runtime_core.rs</small> | v3_provider_json_attempt_has_deliverable_business_content<br/><small>routecodex-v3-runtime/src/hub_v1/operators/provider_compat/provider_attempt_business_content.rs</small> | `v3.provider_response_error_policy_closeout` |
| `v3-relay-sse-business-control-01` | `V3ProviderRespInbound01Raw` → `V3RuntimeStreamObservation` | anchored | observe_v3_provider_sse<br/><small>routecodex-v3-runtime/src/hub_v1/operators/provider_compat/provider_attempt_business_content.rs</small> | V3RuntimeStreamObservation::record_provider_business_content<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_relay_types.rs</small> | `v3.provider_response_error_policy_closeout` |
| `v3-relay-sse-business-admission-01` | `V3RuntimeStreamObservation` → `V3Error01SourceRaised` | anchored | execute_v3_relay_runtime_core<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_runtime_core.rs</small> | V3RuntimeStreamObservation::has_provider_business_content<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_relay_types.rs</small> | `v3.provider_response_error_policy_closeout` |
| `v3-anthropic-json-business-admission-01` | `V3HubRespInbound02Normalized` → `V3Error01SourceRaised` | anchored | run_anthropic_response_graph<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/anthropic/anthropic_relay_runtime/response_closeout.rs</small> | v3_provider_json_attempt_has_deliverable_business_content<br/><small>routecodex-v3-runtime/src/hub_v1/operators/provider_compat/provider_attempt_business_content.rs</small> | `v3.provider_response_error_policy_closeout` |
| `v3-gemini-prompt-filter-terminal-control-01` | `V3HubRespOutbound05ClientSemantic` → `V3RuntimeStreamObservation` | anchored | observe_relay_client_sse_usage_chunk<br/><small>routecodex-v3-runtime/src/hub_v1/skeleton/relay_runtime_shared.rs</small> | V3RuntimeStreamObservation::record_semantic_terminal<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_relay_types.rs</small> | `v3.provider_response_error_policy_closeout` |
| `v3-hub-relay-sse-empty-attempt-01` | `V3ProviderRespInbound01Raw` → `V3Error01SourceRaised` | anchored | build_v3_hub_resp_inbound_02_from_provider_stream_events_for_protocol_with_context<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_relay_runtime/provider_stream_materialization.rs</small> | empty_provider_attempt_failure<br/><small>routecodex-v3-runtime/src/hub_v1/operators/provider_compat/provider_attempt_business_content.rs</small> | `v3.provider_response_error_policy_closeout` |
| `v3-hub-relay-json-empty-attempt-01` | `V3ProviderRespInbound01Raw` → `V3Error01SourceRaised` | anchored | execute_v3_responses_relay_runtime_inner<br/><small>routecodex-v3-runtime/src/hub_v1/codecs/responses/responses_relay_runtime_inner.rs</small> | empty_provider_attempt_failure<br/><small>routecodex-v3-runtime/src/hub_v1/operators/provider_compat/provider_attempt_business_content.rs</small> | `v3.provider_response_error_policy_closeout` |
| `v3-direct-json-empty-attempt-01` | `V3ProviderResp14Raw` → `V3Error01SourceRaised` | anchored | project_provider_raw_to_client_payload_inner<br/><small>routecodex-v3-runtime/src/shared_parts/mod.rs</small> | v3_provider_json_attempt_has_deliverable_business_content<br/><small>routecodex-v3-runtime/src/hub_v1/operators/provider_compat/provider_attempt_business_content.rs</small> | `v3.provider_response_error_policy_closeout` |
| `v3-direct-sse-empty-attempt-01` | `V3ProviderResp14Raw` → `V3Error01SourceRaised` | anchored | collect_direct_sse_attempt_after_terminal_with_hooks<br/><small>routecodex-v3-runtime/src/kernel/direct_runtime_helpers_stream.rs</small> | seal_direct_sse_attempt<br/><small>routecodex-v3-runtime/src/kernel/direct_runtime_helpers_stream.rs</small> | `v3.provider_response_error_policy_closeout` |
| `v3-direct-folded-json-empty-attempt-01` | `V3ProviderResp14Raw` → `V3Error01SourceRaised` | anchored | frame_direct_sse_attempt_as_json<br/><small>routecodex-v3-runtime/src/kernel/direct_runtime_helpers_stream.rs</small> | direct_sse_empty_attempt_failure<br/><small>routecodex-v3-runtime/src/kernel/direct_runtime_helpers_stream.rs</small> | `v3.provider_response_error_policy_closeout` |
