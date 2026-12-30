//! Runtime facade for protocol-ir tool-thinking request hooks.
use super::V3HubRelayRequestError;
pub use crate::protocol_contract::V3ToolThinkingTurnContext;
use routecodex_v3_protocol_ir::chat_process_resp::tool_thinking_hooks as ir;
use serde_json::Value;

pub(crate) fn compile_v3_tool_thinking_turn_context_at_req04(
    payload: &mut Value,
    current_payload_start: usize,
    enabled: bool,
) -> Result<V3ToolThinkingTurnContext, V3HubRelayRequestError> {
    ir::compile_tool_thinking_turn_context(payload, current_payload_start, enabled)
        .map(|context| match context.original_custom_tool_names() {
            Some(names) => V3ToolThinkingTurnContext::enabled(names.clone()),
            None => V3ToolThinkingTurnContext::disabled(),
        })
        .map_err(|error| match error {
            ir::ToolThinkingSchemaError::SchemaInvalid { reason } => {
                V3HubRelayRequestError::ToolThinkingSchemaInvalid { reason }
            }
            ir::ToolThinkingSchemaError::CurrentPayloadBoundaryInvalid { start, len } => {
                V3HubRelayRequestError::CurrentPayloadBoundaryInvalid { start, len }
            }
        })
}

pub(crate) fn current_v3_tool_thinking_payload_start(payload: &Value) -> Result<usize, String> {
    ir::current_payload_start(payload)
}

pub(crate) fn is_v3_tool_thinking_output_continuation(payload: &Value) -> bool {
    ir::is_output_continuation(payload)
}
