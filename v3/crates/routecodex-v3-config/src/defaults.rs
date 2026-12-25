use crate::entry_protocol_validation::endpoint_patterns;
use crate::{
    V3EntryProtocolBindingAuthoringConfig, V3EntryProtocolExecutionMode, V3HubFixedNode,
    V3HubHookAuthoringConfig, V3HubHookPhase, V3HubHookRequirement, V3HubResourceAuthoringConfig,
    V3HubResourceKind, V3HubResourceScope, V3HubV1AuthoringConfig,
    V3ServerExecutionAuthoringConfig,
};
use std::collections::BTreeMap;

pub(crate) fn default_hub_v1_authoring() -> V3HubV1AuthoringConfig {
    V3HubV1AuthoringConfig {
        skeleton: "hub_v1".to_string(),
        entry_protocols: crate::governance_tables::protocol_governance_rows()
            .iter()
            .filter(|row| row.2)
            .map(|row| row.0.to_owned())
            .collect(),
        hook_set_id: "hub_v1.default".to_string(),
        entry_protocol_bindings: vec![
            V3EntryProtocolBindingAuthoringConfig {
                entry_protocol: "responses".to_string(),
                endpoint_patterns: endpoint_patterns("responses"),
                execution_mode: V3EntryProtocolExecutionMode::Direct,
                protocol_profile_owner: "v3.entry_protocol_registry_contract".to_string(),
                implemented: true,
                forbidden_reentry_behavior:
                    "Responses endpoint must not fall through to relay or pending runtime."
                        .to_string(),
                runtime_owner_symbol: Some(
                    "execute_v3_responses_direct_runtime_kernel_with_shared_state_and_default_transport_debug"
                        .to_string(),
                ),
                runtime_owner_path: Some(
                    "v3/crates/routecodex-v3-runtime/src/kernel.rs"
                        .to_string(),
                ),
                pending_owner_symbol: None,
                pending_owner_path: None,
            },
            V3EntryProtocolBindingAuthoringConfig {
                entry_protocol: "anthropic".to_string(),
                endpoint_patterns: endpoint_patterns("anthropic"),
                execution_mode: V3EntryProtocolExecutionMode::Direct,
                protocol_profile_owner: "v3.entry_protocol_registry_contract".to_string(),
                implemented: true,
                forbidden_reentry_behavior:
                    "Anthropic Messages endpoint must use its declared Direct or Relay runtime owner and must not fall through to another protocol's runtime or pending runtime."
                        .to_string(),
                runtime_owner_symbol: Some(
                    "execute_v3_anthropic_direct_server_outcome".to_string(),
                ),
                runtime_owner_path: Some(
                    "v3/crates/routecodex-v3-server/src/executors.rs".to_string(),
                ),
                pending_owner_symbol: None,
                pending_owner_path: None,
            },
            V3EntryProtocolBindingAuthoringConfig {
                entry_protocol: "openai_chat".to_string(),
                endpoint_patterns: endpoint_patterns("openai_chat"),
                execution_mode: V3EntryProtocolExecutionMode::Direct,
                protocol_profile_owner: "v3.entry_protocol_registry_contract".to_string(),
                implemented: true,
                forbidden_reentry_behavior:
                    "OpenAI Chat endpoint must not fall through to generic foundation pending."
                        .to_string(),
                runtime_owner_symbol: Some(
                    "execute_v3_openai_chat_direct_server_outcome".to_string(),
                ),
                runtime_owner_path: Some(
                    "v3/crates/routecodex-v3-server/src/executors.rs".to_string(),
                ),
                pending_owner_symbol: None,
                pending_owner_path: None,
            },
            V3EntryProtocolBindingAuthoringConfig {
                entry_protocol: "gemini".to_string(),
                endpoint_patterns: endpoint_patterns("gemini"),
                execution_mode: V3EntryProtocolExecutionMode::Direct,
                protocol_profile_owner: "v3.gemini_relay_runtime_integration".to_string(),
                implemented: true,
                forbidden_reentry_behavior:
                    "Gemini endpoint must use its declared Direct or Relay runtime owner and must not fall through to another protocol's runtime or pending runtime."
                        .to_string(),
                runtime_owner_symbol: Some(
                    "execute_v3_gemini_direct_server_outcome".to_string(),
                ),
                runtime_owner_path: Some(
                    "v3/crates/routecodex-v3-server/src/executors.rs".to_string(),
                ),
                pending_owner_symbol: None,
                pending_owner_path: None,
            },
            V3EntryProtocolBindingAuthoringConfig {
                entry_protocol: "openai_images".to_string(),
                endpoint_patterns: endpoint_patterns("openai_images"),
                execution_mode: V3EntryProtocolExecutionMode::Direct,
                protocol_profile_owner: "v3.entry_protocol_registry_contract".to_string(),
                implemented: true,
                forbidden_reentry_behavior:
                    "OpenAI Images endpoint must enter its Direct runtime owner and must not enter Chat Process, Relay, or pending runtime."
                        .to_string(),
                runtime_owner_symbol: Some(
                    "execute_v3_openai_images_direct_server_outcome".to_string(),
                ),
                runtime_owner_path: Some(
                    "v3/crates/routecodex-v3-server/src/executors.rs".to_string(),
                ),
                pending_owner_symbol: None,
                pending_owner_path: None,
            },
        ],
        resources: BTreeMap::from([
            (
                "metadata_center".to_string(),
                V3HubResourceAuthoringConfig {
                    kind: V3HubResourceKind::Control,
                    scope: V3HubResourceScope::Request,
                },
            ),
            (
                "error_chain".to_string(),
                V3HubResourceAuthoringConfig {
                    kind: V3HubResourceKind::Error,
                    scope: V3HubResourceScope::Request,
                },
            ),
            (
                "debug_artifact".to_string(),
                V3HubResourceAuthoringConfig {
                    kind: V3HubResourceKind::Debug,
                    scope: V3HubResourceScope::Debug,
                },
            ),
            (
                "snapshot_buffer".to_string(),
                V3HubResourceAuthoringConfig {
                    kind: V3HubResourceKind::Snapshot,
                    scope: V3HubResourceScope::Debug,
                },
            ),
            (
                "provider_health".to_string(),
                V3HubResourceAuthoringConfig {
                    kind: V3HubResourceKind::ProviderHealth,
                    scope: V3HubResourceScope::Provider,
                },
            ),
        ]),
        hooks: default_hub_v1_hooks(),
    }
}

fn default_hub_v1_hooks() -> Vec<V3HubHookAuthoringConfig> {
    let mut hooks = Vec::new();
    let mut order = 0_u32;
    for node in V3HubFixedNode::ALL {
        for phase in V3HubHookPhase::ALL {
            let optional_disabled = node == V3HubFixedNode::V3HubReqInbound02Normalized
                && phase == V3HubHookPhase::Exit;
            let allowed_resources = match (node, phase) {
                (V3HubFixedNode::V3HubReqInbound02Normalized, V3HubHookPhase::Entry) => {
                    vec!["metadata_center".to_string()]
                }
                _ => Vec::new(),
            };
            let forbidden_resources = Vec::new();
            hooks.push(V3HubHookAuthoringConfig {
                hook_id: format!(
                    "hub_v1.{}.{}.not_implemented",
                    node.node_id(),
                    phase.as_str()
                ),
                node,
                phase,
                requirement: if optional_disabled {
                    V3HubHookRequirement::Optional
                } else {
                    V3HubHookRequirement::Required
                },
                enabled: !optional_disabled,
                priority: 0,
                order,
                allowed_resources,
                forbidden_resources,
            });
            order += 1;
        }
    }
    hooks
}

pub(crate) fn default_server_execution() -> V3ServerExecutionAuthoringConfig {
    V3ServerExecutionAuthoringConfig {
        allowed_modes: vec!["direct".to_string(), "relay".to_string()],
        allowed_invocation_sources: vec![
            "client".to_string(),
            "refill".to_string(),
            "dry_run".to_string(),
        ],
        allowed_transports: vec!["json".to_string(), "sse".to_string()],
        attempt_store: Default::default(),
    }
}
