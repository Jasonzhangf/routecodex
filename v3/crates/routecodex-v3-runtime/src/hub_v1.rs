mod common;
#[path = "hub_v1/relay_failure_output.rs"]
mod relay_failure_output;
pub mod skeleton;
pub(crate) use common::{
    v3_feature_enabled_for_server, v3_tool_thinking_enabled_for_server, V3HubOpaquePayload,
    V3HubResponsePayload, V3HubResponseToolCall,
};
pub use common::{
    V3HubEntryProtocol, V3HubInvocationSource, V3HubRelayToolKind, V3HubRequestSemanticProtocol,
    V3HubResponseNormalizedKind, V3HubResponseTerminality, V3HubTargetResolution,
    V3HubTransportIntent, V3ProviderCompatProfileId,
};
pub use common::{V3HubExecutionMode, V3HubProviderWireProtocol};
mod protocol_content_layout;
pub(crate) use protocol_content_layout::protocol_content_layout;
mod provider_compat_error;
pub(crate) use provider_compat_error::classify_v3_provider_compat_error;
pub(crate) use provider_compat_error::provider_request_payload_source;
pub use provider_compat_error::{
    extract_v3_provider_compat_boundary_field, provider_compat_boundary_source,
    V3ProviderCompatError, V3ProviderCompatErrorClassification,
};

#[path = "hub_v1/operators/provider_compat/provider_request_dry_run.rs"]
mod provider_request_dry_run;
pub(crate) use provider_request_dry_run::{
    captured_provider_response_for_dry_run, is_captured_provider_response_for_dry_run,
    V3ProviderRequestDryRunNoNetworkTransport,
};
mod provider_compat_shared;
pub(crate) use provider_compat_shared::{
    construct_direct_provider_transport, is_v3_retain_request_cipher,
    provider_protocol_compat_id, provider_wire_protocol_for_provider_type,
    provider_wire_protocol_for_selected_candidate,
    v3_provider_profile_requires_upstream_sse,
};
#[cfg(test)]
use provider_compat_shared::{
    build_v3_provider_transport_request_from_parts, V3ProviderWireTransportContext,
};
#[path = "hub_v1/skeleton/relay_runtime_shared.rs"]
mod relay_runtime_shared;
#[cfg(test)]
pub(crate) use relay_runtime_shared::handle_provider_failure_with_response_code_and_active_keys;
#[cfg(test)]
pub(crate) use relay_runtime_shared::V3RelayErrorShape;
pub(crate) use relay_runtime_shared::{
    bind_v3_selected_business_auth_kind, build_v3_relay_observability,
    build_v3_runtime_provider_failed_attempt_evidence_from_error,
    build_v3_runtime_provider_failed_attempt_evidence_from_response, error_output,
    external_http_witness_from_provider_error, external_http_witness_head,
extract_error_type_style, extract_message_type_style, provider_pool_exhausted_source,
    provider_request_failure, provider_runtime_failure,
    push_sse_response_chain_trace, relay_external_kind_label, server_routing_group,
    terminalize_provider_failure, wrap_v3_relay_client_sse_usage_observation,
    V3RelayCommittedSseStream, V3RelayProjectedSseStream, V3RelayProviderFailure,
};
pub(crate) use crate::provider_target::{build_v3_direct_provider_target, provider_target};
#[path = "hub_v1/skeleton/relay_runtime_core.rs"]
mod relay_runtime_core;
#[path = "hub_v1/relay_request_ingress.rs"]
mod relay_request_ingress;
#[cfg(test)]
pub(crate) use relay_runtime_core::v3_relay_transport_response_timeout;
pub(crate) use relay_runtime_core::{
    v3_relay_transport_send_timeout, V3RelayCoreError, V3RelayProtocolCodec,
};
#[path = "hub_v1/codecs/responses/responses_openai_codec.rs"]
mod responses_openai_codec;
pub use openai_chat_sse_tree::*;
pub(crate) use responses_openai_codec::build_v3_chat_assistant_message_from_responses_output_item;
pub(crate) use responses_openai_codec::build_v3_chat_assistant_reasoning_message_from_responses_output_item;
pub(crate) use responses_openai_codec::build_v3_chat_canonical_request_from_responses_payload_for_req_inbound;
pub use responses_sse_tree::*;
pub use routecodex_v3_protocols::sse_trees::anthropic_sse_tree;
pub use routecodex_v3_protocols::sse_trees::openai_chat_sse_tree;
pub use routecodex_v3_protocols::sse_trees::responses_sse_tree;
pub use routecodex_v3_protocols::sse_trees::sse_table_engine;
pub use routecodex_v3_protocols::sse_trees::sse_terminal_fsm;
#[path = "hub_v1/sse_trees/stream_transducer.rs"]
mod stream_transducer;
pub(crate) use stream_transducer::SseStreamTransducer;
#[path = "hub_v1/operators/outbound_format/client_metadata_projection.rs"]
mod client_metadata_projection;
#[path = "hub_v1/operators/outbound_format/outbound_format_policy_chip.rs"]
mod outbound_format_policy_chip;
#[path = "hub_v1/operators/outbound_format/request_outbound_builtin_tool_projection.rs"]
mod request_outbound_builtin_tool_projection;
#[path = "hub_v1/operators/outbound_format/request_outbound_format.rs"]
mod request_outbound_format;
pub(crate) use outbound_format_policy_chip::{
    classify_chat_provider_tool_kind, classify_responses_text_format, emit_standard_stream,
    function_tool_retained_fields, gemini_native_role, is_assistant_role,
    is_gemini_excluded_tool_declaration_type, is_gemini_native_excluded_field,
    is_gemini_reasoning_effort_level, is_gemini_tool_choice_field, is_hosted_tool_search_kind,
    is_non_assistant_role, is_required_tool_choice_kind, is_retained_custom_tool_field,
    is_retained_tool_result_part_type, is_retained_tool_search_field, is_system_instruction_role,
    is_tool_result_role, is_unmapped_openai_search_kind, outbound_target_name, role_wire_alias,
    supports_gemini_reasoning, ChatProviderToolKindClass, ResponsesTextFormatClass,
};
#[path = "hub_v1/operators/outbound_format/request_outbound_mcp_names.rs"]
mod request_outbound_mcp_names;
#[path = "hub_v1/operators/outbound_format/request_outbound_metadata.rs"]
mod request_outbound_metadata;
#[path = "hub_v1/operators/outbound_format/request_outbound_tool_id.rs"]
mod request_outbound_tool_id;
pub(crate) use request_outbound_format::{
    build_v3_anthropic_provider_request_source_from_chat_canonical_with_drops,
    build_v3_openai_chat_standard_request_from_chat_canonical_recording,
    build_v3_openai_responses_standard_request_for_selected_target_with_drops,
    build_v3_openai_responses_standard_request_for_selected_target_with_drops_and_options,
    normalize_v3_openai_responses_provider_request_payload, project_gemini_store_to_wire,
};
#[path = "hub_v1/codecs/anthropic/anthropic_codec_tool_projection.rs"]
mod anthropic_codec_tool_projection;
#[path = "hub_v1/codecs/anthropic/anthropic_request_field_projection.rs"]
mod anthropic_request_field_projection;

mod req_inbound_01_client_raw;
pub use req_inbound_01_client_raw::*;
mod req_inbound_02_normalized;
pub use req_inbound_02_normalized::*;
mod req_chat_process_04_governed;
pub use req_chat_process_04_governed::build_v3_hub_req_chat_process_04_from_v3_hub_req_inbound_02;
pub use req_chat_process_04_governed::V3HubReqChatProcess04Governed;
mod req_execution_05_planned;
pub use req_execution_05_planned::*;
mod req_target_06_resolved;
pub use req_target_06_resolved::*;
mod req_outbound_07_provider_semantic;
pub use req_outbound_07_provider_semantic::*;
#[path = "hub_v1/operators/provider_compat/provider_req_compat_06_drop.rs"]
mod provider_req_compat_06_drop;
mod provider_req_compat_06_provider_compat;
pub use provider_req_compat_06_drop::*;
pub use provider_req_compat_06_provider_compat::*;
mod provider_req_outbound_08_wire_payload;
pub use provider_req_outbound_08_wire_payload::*;
mod provider_req_outbound_09_transport_request;
pub use provider_req_outbound_09_transport_request::*;
mod provider_resp_inbound_01_raw;
pub use provider_resp_inbound_01_raw::*;
mod provider_resp_compat_02_provider_compat;
pub use provider_resp_compat_02_provider_compat::*;
#[path = "hub_v1/sse_trees/provider_sse_json_codec.rs"]
mod provider_sse_json_codec;
pub use provider_sse_json_codec::v3_direct_responses_finish_reason;
pub(crate) use provider_sse_json_codec::*;
#[path = "hub_v1/operators/provider_compat/provider_attempt_business_content.rs"]
mod provider_attempt_business_content;
pub(crate) use provider_attempt_business_content::*;
#[path = "hub_v1/operators/chat_process_resp/resp_chat_process_complete_chat_sse.rs"]
mod resp_chat_process_complete_chat_sse;
pub(crate) use resp_chat_process_complete_chat_sse::{
    projected_sse_frame_input, V3RelayCompleteResponseError,
};
#[cfg(test)]
#[path = "hub_v1/sse_trees/provider_sse_json_codec_mcp_namespace_tests.rs"]
mod provider_sse_json_codec_mcp_namespace_tests;
mod resp_inbound_02_normalized;
pub use resp_inbound_02_normalized::*;
mod resp_chat_process_03_governed;
pub use resp_chat_process_03_governed::*;
#[path = "hub_v1/operators/chat_process_resp/resp_chat_process_codex_integer_values.rs"]
mod resp_chat_process_codex_integer_values;
pub use responses_relay_runtime::execute_v3_responses_relay_runtime_with_default_transport_health;
mod resp_outbound_05_client_semantic;
pub(crate) use resp_outbound_05_client_semantic::InverseProjectClientResponseOperator;
mod server_resp_outbound_06_client_frame;
pub(crate) use server_resp_outbound_06_client_frame::{
    execute_v3_operation_runner_response_frame_committed_client_sse,
    FrameCommittedClientResponseJsonOperator,
};

#[path = "hub_v1/skeleton/relay_request.rs"]
mod relay_request;
pub use relay_request::*;
#[path = "hub_v1/operators/chat_process_resp/tool_thinking_hooks.rs"]
mod tool_thinking_hooks;
pub use tool_thinking_hooks::*;
#[path = "hub_v1/codecs/anthropic/anthropic_codec.rs"]
mod anthropic_codec;
pub use anthropic_codec::*;
#[path = "hub_v1/codecs/openai_chat/openai_chat_codec.rs"]
mod openai_chat_codec;
pub use openai_chat_codec::*;
#[path = "hub_v1/codecs/gemini/gemini_codec.rs"]
mod gemini_codec;
#[path = "hub_v1/codecs/gemini/gemini_responses_codec.rs"]
mod gemini_responses_codec;
#[path = "hub_v1/codecs/gemini/gemini_terminal_semantics.rs"]
mod gemini_terminal_semantics;
pub use gemini_codec::*;
#[path = "hub_v1/codecs/gemini/gemini_request_normalization.rs"]
mod gemini_request_normalization;
pub use gemini_request_normalization::*;
#[path = "hub_v1/codecs/gemini/gemini_relay_runtime.rs"]
mod gemini_relay_runtime;
pub(crate) use gemini_relay_runtime::gemini_model_from_endpoint_path;
pub use gemini_relay_runtime::*;
#[path = "hub_v1/codecs/openai_chat/openai_chat_relay_runtime.rs"]
mod openai_chat_relay_runtime;
pub use openai_chat_relay_runtime::*;
#[path = "hub_v1/codecs/responses/responses_relay_runtime.rs"]
mod responses_relay_runtime;
pub use responses_relay_runtime::*;
#[path = "hub_v1/codecs/anthropic/anthropic_relay_hooks.rs"]
mod anthropic_relay_hooks;
pub use anthropic_relay_hooks::*;
#[path = "hub_v1/codecs/anthropic/anthropic_relay_runtime.rs"]
mod anthropic_relay_runtime;
pub use anthropic_relay_runtime::*;
#[path = "hub_v1/codecs/anthropic/anthropic_relay_runtime_codec.rs"]
mod anthropic_relay_runtime_codec;
pub use anthropic_relay_runtime_codec::*;
#[path = "hub_v1/skeleton/relay_sse_hooks.rs"]
mod relay_sse_hooks;
#[path = "hub_v1/skeleton/resource_hooks.rs"]
mod resource_hooks;
#[path = "hub_v1/operators/chat_process_resp/usage_normalization.rs"]
pub mod usage_normalization;
pub use resource_hooks::*;

// The request-local declared namespace identity inverse used by the Direct
// Responses response owner. Both share the single traversal in
// `request_outbound_mcp_names` with the Relay and cross-protocol callers.
pub(crate) use request_outbound_mcp_names::restore_v3_responses_namespace_in_value as restore_v3_responses_namespace_identities;

#[cfg(test)]
#[path = "hub_v1/skeleton/tests.rs"]
mod tests;

#[cfg(test)]
#[path = "hub_v1/stage_table_node_tests.rs"]
mod stage_table_node_tests;
