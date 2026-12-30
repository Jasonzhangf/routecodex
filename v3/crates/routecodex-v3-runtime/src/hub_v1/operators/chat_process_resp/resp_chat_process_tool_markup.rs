//! Runtime adapter for protocol-ir Chat Process tool-markup.
use super::resp_chat_process_03_governed::{
    wire_protocol, V3HubRelayResponseError, V3HubRelaySerializedToolContext,
};
use super::V3HubRespInbound02Normalized;
use routecodex_v3_protocol_ir::chat_process_resp::tool_markup::{
    govern_thinking_tags, govern_tool_markup, ThinkingTagProjection,
};
use std::sync::Arc;

pub(super) fn govern(
    input: &mut V3HubRespInbound02Normalized,
    context: &V3HubRelaySerializedToolContext,
) -> Result<(), V3HubRelayResponseError> {
    let mut next = input.provider_payload().as_ref().clone();
    govern_tool_markup(&mut next, wire_protocol(input.semantic_protocol()), context)?;
    *input.provider_payload_mut() = Arc::new(next);
    Ok(())
}

pub(super) fn govern_thinking(input: &mut V3HubRespInbound02Normalized) {
    let mut next = input.provider_payload().as_ref().clone();
    govern_thinking_tags(
        &mut next,
        wire_protocol(input.semantic_protocol()),
        |text, has_tools| {
            let projection =
                routecodex_v3_protocol_ir::direct_thinking_compat::project_v3_thinking_tag_text_with_tools(
                    text, has_tools,
                );
            ThinkingTagProjection {
                visible: projection.visible,
                reasoning: projection.reasoning,
                tag_observed: projection.tag_observed,
            }
        },
    );
    *input.provider_payload_mut() = Arc::new(next);
}
