//! refill 决策：共享的有界续写策略、工具调用事实提取与治理事实握手结构。

use serde_json::Value;

use super::*;

/// The single shared refill policy for Direct-registered hooks and Relay.
/// Contract: no governed tool call AND no source-explicit non-empty summary AND
/// a remaining consecutive-refill budget ask for one more execution. A real
/// error never reaches this decision (it is handled by the Error chain first).
/// 0 disables refill; N allows at most N new executions beyond the original.
pub(crate) fn decide_v3_chat_process_refill(
    has_tool_calls: bool,
    has_source_summary: bool,
    response_completed: bool,
    refill_used: u32,
    max_consecutive_refills: u32,
) -> V3ChatProcessRefillDisposition {
    if !response_completed
        || has_tool_calls
        || has_source_summary
        || refill_used >= max_consecutive_refills
    {
        V3ChatProcessRefillDisposition::Deliver
    } else {
        V3ChatProcessRefillDisposition::RequestRefill
    }
}

/// Map a Responses canonical output item type to its governed tool-call kind.
///
/// This is the single structural classifier used by the Direct refill fact
/// extractor. It accepts the complete call item types produced by the
/// Responses wire contract and the `*_call` suffix for opaque hosted call
/// shapes. Output items (`*_output`) are explicitly rejected even when they
/// carry a `call_id`, because an output is not a new tool call.
fn v3_governed_tool_call_kind(item_type: &str) -> Option<V3HubRelayToolKind> {
    match item_type {
        "function_call" | "function" => Some(V3HubRelayToolKind::Function),
        "custom_tool_call" | "custom" => Some(V3HubRelayToolKind::Custom),
        "tool_search_call" | "tool_search" | "web_search_call" | "web_search" => {
            Some(V3HubRelayToolKind::Native)
        }
        "mcp_call" | "mcp" => Some(V3HubRelayToolKind::Mcp),
        "computer_call"
        | "computer"
        | "code_interpreter_call"
        | "code_interpreter"
        | "local_shell_call"
        | "local_shell"
        | "image_generation_call"
        | "image_generation" => Some(V3HubRelayToolKind::Native),
        other if other.ends_with("_call") => Some(V3HubRelayToolKind::Native),
        _ => None,
    }
}

/// Structural tool-call facts for Direct response payloads.
///
/// Direct does not run the Relay `Resp03` governance stage, so the refill
/// decision still needs one source for "has a real tool call". Only emptiness
/// is consumed by the policy; call identity fields are populated for the
/// shared `V3HubResponseToolCall` shape and must not be projected into any
/// business payload.
pub(crate) fn collect_v3_governed_response_tool_calls(
    payload: &Value,
) -> Vec<V3HubResponseToolCall> {
    payload
        .get("output")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    let item_type = item.get("type").and_then(Value::as_str)?;
                    if item_type.ends_with("_output") {
                        return None;
                    }
                    let kind = v3_governed_tool_call_kind(item_type)?;
                    let call_id = item
                        .get("call_id")
                        .or_else(|| item.get("id"))
                        .and_then(Value::as_str)
                        .filter(|value| !value.trim().is_empty())
                        .unwrap_or_default()
                        .to_string();
                    let name = item
                        .get("name")
                        .and_then(Value::as_str)
                        .filter(|value| !value.trim().is_empty())
                        .unwrap_or(item_type)
                        .to_string();
                    Some(V3HubResponseToolCall {
                        call_id,
                        name,
                        kind,
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The explicit continuation instruction appended as the last user turn of a
/// bounded refill request. It asks the model to keep going and to call a tool
/// when the task still needs one, so a silent stop can recover without the
/// proxy inventing any business content.
pub(crate) const V3_CHAT_PROCESS_REFILL_INSTRUCTION: &str =
    "继续执行尚未完成的任务；需要工具时直接调用工具；如果任务已完成，请给出完成总结。";

/// Compiled request-local refill budget. This is the single runtime accessor so
/// the selection decision and the launch decision cannot drift. The compiled
/// `internal.toml` value is the only production source; the config crate's
/// effective accessor exists so public-entry tests can inject the same typed
/// policy input.
pub(crate) fn v3_chat_process_refill_max_consecutive() -> u32 {
    routecodex_v3_config::internal::v3_effective_chat_process_refill_max()
}

/// Facts the Chat Process owner hands back to the Relay response-hook caller so
/// Runtime can apply the shared refill policy without re-reading the governed
/// payload or duplicating a decision.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct V3ChatProcessGovernedFacts {
    pub(crate) has_tool_calls: bool,
    /// Source-explicit non-empty summary captured BEFORE governance could
    /// synthesize RCC reasoning summary content.
    pub(crate) has_source_summary: bool,
}
