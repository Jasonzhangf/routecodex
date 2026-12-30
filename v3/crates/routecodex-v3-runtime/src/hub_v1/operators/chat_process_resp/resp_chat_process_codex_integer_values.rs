//! Runtime facade for protocol-ir Codex integer normalization.
use serde_json::Value;

/// The registered Codex shell tools declare integer fields but some Relay
/// providers return an integral JSON float. Restore that exact client type
/// only for those fields after the complete tool call has been governed.
pub(crate) fn normalize_v3_codex_integer_tool_values_at_resp03(
    request: &Value,
    response: &mut Value,
) {
    routecodex_v3_protocol_ir::chat_process_resp::codex_integer_values::normalize_codex_integer_tool_values_at_resp03(
        request,
        response,
    )
}
