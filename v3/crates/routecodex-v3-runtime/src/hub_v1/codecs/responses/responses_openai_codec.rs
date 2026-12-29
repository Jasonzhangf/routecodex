//! Runtime compatibility facade for the Responses request inbound conversion.
//! The conversion implementation lives in `routecodex-v3-protocol-ir`.

use super::V3HubEntryProtocol;
use serde_json::Value;

pub(crate) use routecodex_v3_protocol_ir::responses_request_inbound::{
    append_v3_openai_chat_message_preserving_tool_adjacency,
    build_v3_chat_assistant_message_from_responses_output_item,
    build_v3_chat_assistant_reasoning_message_from_responses_output_item,
    build_v3_chat_canonical_request_from_responses_payload_for_req_inbound,
    build_v3_chat_canonical_request_from_responses_payload_for_req_inbound_compat,
    is_native_search_history_item, is_registered_codex_tool_schema, native_search_item,
    project_v3_responses_tool_call_to_openai_chat, responses_image_url,
    responses_tool_output_content, RESPONSES_NATIVE_SEARCH_ITEM_EXTENSION,
    RESPONSES_REASONING_ITEMS_EXTENSION,
};

pub(super) fn build_v3_chat_canonical_request_from_responses_semantic(
    payload: &Value,
    entry_protocol: V3HubEntryProtocol,
) -> Result<Value, String> {
    routecodex_v3_protocol_ir::responses_request_inbound::build_v3_chat_canonical_request_from_responses_semantic(
        payload,
        entry_protocol == V3HubEntryProtocol::Responses,
    )
}
