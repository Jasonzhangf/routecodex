pub(crate) use super::common::V3ChatProcessRefillDisposition;
use super::*;
use crate::hub_v1::relay_sse_hooks::V3RelaySseHookCatalog;
use crate::operation_runner::{
    run_v3_single_node_operator, OperationRunnerError, V3OperationGraph,
};
use crate::tool_markup::{
    scan_tool_markup, ParsedToolCall, ToolMarkupDeclarations, ToolMarkupIdentity, ToolMarkupKind,
    ToolMarkupParamKind, ToolMarkupSegment,
};
use pipeline_runtime::{Operator, OperatorContext, ValueType};
use serde::de::{MapAccess, Visitor};
use serde::{Deserialize, Deserializer};
use serde_json::{json, Map, Value};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::fmt;
use std::ops::Deref;
use std::sync::{Arc, Mutex};

#[path = "operators/chat_process_resp/resp_chat_process_tool_markup.rs"]
mod tool_markup;
pub(crate) use tool_markup::harvest_chat_text;

include!("operators/chat_process_resp/resp_chat_process_03_governed_provider_identity.rs");

crate::operation_runner::define_graph_callback_operator!(
    GovernChatResponseGraphOperator,
    "routecodex.v3.operation.govern_chat_response"
);

#[derive(Debug, Clone, PartialEq, Eq)]
struct V3ToolThinkingFields {
    reason: String,
    goal_alignment_confidence: Option<u8>,
}

/// Parse a governed object once. Ambiguous keys leave the original text opaque.
pub(crate) fn parse_v3_resp03_unambiguous_object(raw: &str) -> Option<Value> {
    struct ObjectVisitor;
    impl<'de> Visitor<'de> for ObjectVisitor {
        type Value = Map<String, Value>;

        fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("a JSON object")
        }

        fn visit_map<M>(self, mut map: M) -> Result<Self::Value, M::Error>
        where
            M: MapAccess<'de>,
        {
            let mut object = Map::new();
            while let Some(key) = map.next_key::<String>()? {
                if object.contains_key(&key) {
                    return Err(serde::de::Error::custom("ambiguous object key"));
                }
                object.insert(key, map.next_value::<Value>()?);
            }
            Ok(object)
        }
    }
    let mut deserializer = serde_json::Deserializer::from_str(raw);
    let object = deserializer.deserialize_map(ObjectVisitor).ok()?;
    deserializer.end().ok()?;
    Some(Value::Object(object))
}

fn parse_v3_tool_thinking_fields_from_object_at_resp03(
    object: &serde_json::Map<String, Value>,
) -> Result<V3ToolThinkingFields, &'static str> {
    let reason = object
        .get("reason")
        .and_then(Value::as_str)
        .map(str::trim)
        .map(str::to_string)
        .filter(|value| !value.is_empty())
        .ok_or("reason")?;
    let confidence = match object.get("goal_alignment_confidence") {
        Some(Value::Number(value)) => Some(
            value
                .as_u64()
                .filter(|value| *value <= 100)
                .map(|value| value as u8)
                .ok_or("goal_alignment_confidence")?,
        ),
        Some(_) => return Err("goal_alignment_confidence"),
        None => None,
    };
    Ok(V3ToolThinkingFields {
        reason,
        goal_alignment_confidence: confidence,
    })
}

fn v3_is_gemini_tool_call_object_at_resp03(object: &serde_json::Map<String, Value>) -> bool {
    object.contains_key("functionCall")
        || object.contains_key("functionResponse")
        || object.get("type").and_then(Value::as_str) == Some("functionCall")
}

fn v3_tool_thinking_object_reason_at_resp03(
    object: &serde_json::Map<String, Value>,
) -> Option<V3ToolThinkingFields> {
    if v3_is_gemini_tool_call_object_at_resp03(object) {
        return None;
    }
    let fields = parse_v3_tool_thinking_fields_from_object_at_resp03(object).ok()?;
    Some(fields)
}

fn v3_tool_thinking_fields_from_parameter_value_at_resp03(
    value: &Value,
) -> Option<V3ToolThinkingFields> {
    match value {
        Value::Object(object) => v3_tool_thinking_object_reason_at_resp03(object),
        Value::String(text) => parse_v3_resp03_unambiguous_object(text)
            .as_ref()
            .and_then(v3_tool_thinking_fields_from_parameter_value_at_resp03),
        _ => None,
    }
}

/// Custom/free-form tools carry their native input as a string.  The only
/// governed wrapper accepted at Resp03 is an explicit JSON object inside that
/// string: `{"input":"<native>","reason":"...",...}`.  A malformed or
/// incomplete wrapper is deliberately not recovered.
fn v3_custom_tool_thinking_wrapper_at_resp03(
    object: &serde_json::Map<String, Value>,
) -> Option<(V3ToolThinkingFields, String)> {
    if let Ok(fields) = parse_v3_tool_thinking_fields_from_object_at_resp03(object) {
        let native_input = object.get("input")?.as_str()?.to_string();
        return Some((fields, native_input));
    }
    let raw_input = object.get("input")?.as_str()?.trim();
    let wrapper = if raw_input.starts_with('"') {
        let mut de = serde_json::Deserializer::from_str(raw_input);
        let encoded_wrapper = String::deserialize(&mut de).ok()?;
        de.end().ok()?;
        parse_v3_resp03_unambiguous_object(&encoded_wrapper)?
    } else {
        parse_v3_resp03_unambiguous_object(raw_input)?
    };
    let wrapper = wrapper.as_object()?;
    let fields = parse_v3_tool_thinking_fields_from_object_at_resp03(wrapper).ok()?;
    let native_input = recognized_v3_custom_tool_wrapper_input_at_resp03(wrapper)?.to_string();
    Some((fields, native_input))
}

/// The complete registered custom wrapper boundary. Unknown business fields
/// make the whole value opaque; they never authorize an inner-input inverse.
/// Auxiliary-field semantics remain owned by the Tool-Thinking parser.
pub(super) fn recognized_v3_custom_tool_wrapper_input_at_resp03(
    wrapper: &Map<String, Value>,
) -> Option<&str> {
    if wrapper.keys().any(|key| {
        !matches!(
            key.as_str(),
            "input" | "reason" | "goal_alignment_confidence" | "model_id"
        )
    }) {
        return None;
    }
    wrapper.get("input")?.as_str()
}

fn strip_v3_tool_thinking_fields_from_object_at_resp03(
    object: &mut serde_json::Map<String, Value>,
) {
    if v3_is_gemini_tool_call_object_at_resp03(object) {
        return;
    }
    if v3_is_tool_call_object_at_resp03(object) {
        if object.get("type").and_then(Value::as_str) == Some("custom_tool_call") {
            if let Some((_fields, native_input)) = v3_custom_tool_thinking_wrapper_at_resp03(object)
            {
                object.insert("input".to_string(), Value::String(native_input));
                object.remove("reason");
                object.remove("goal_alignment_confidence");
                object.remove("model_id");
            }
            return;
        }
        // `model_id` is a legacy auxiliary compatibility field. Req04 never
        // injects it; Resp03 owns its removal even when it sits on the call
        // envelope instead of the parameter object.
        object.remove("model_id");
        if object.get("type").and_then(Value::as_str) == Some("tool_use") {
            if let Some(value) = object.get_mut("input") {
                strip_v3_tool_thinking_fields_from_parameter_value_at_resp03(value);
            }
        } else if let Some(function) = object.get_mut("function").and_then(Value::as_object_mut) {
            if let Some(value) = function.get_mut("arguments") {
                strip_v3_tool_thinking_fields_from_parameter_value_at_resp03(value);
            }
        } else if let Some(value) = object.get_mut("arguments") {
            strip_v3_tool_thinking_fields_from_parameter_value_at_resp03(value);
        }
    }
}

fn strip_v3_tool_thinking_fields_from_parameter_value_at_resp03(value: &mut Value) {
    match value {
        Value::Object(object) => {
            if v3_tool_thinking_object_reason_at_resp03(object).is_some() {
                object.remove("reason");
                object.remove("goal_alignment_confidence");
            }
            // `model_id` is a legacy auxiliary field. Req04 never injects it;
            // Resp03 owns its compatibility removal even when the rest of the
            // auxiliary object is missing or invalid.
            object.remove("model_id");
        }
        Value::String(text) => {
            let Some(mut parsed) = parse_v3_resp03_unambiguous_object(text) else {
                return;
            };
            let Some(parsed_object) = parsed.as_object() else {
                return;
            };
            let has_valid_tool_thinking =
                v3_tool_thinking_object_reason_at_resp03(parsed_object).is_some();
            if !has_valid_tool_thinking && !parsed_object.contains_key("model_id") {
                return;
            }
            if let Some(parsed_object) = parsed.as_object_mut() {
                if has_valid_tool_thinking {
                    parsed_object.remove("reason");
                    parsed_object.remove("goal_alignment_confidence");
                }
                parsed_object.remove("model_id");
            }
            if let Ok(serialized) = serde_json::to_string(&parsed) {
                *text = serialized;
            }
        }
        _ => {}
    }
}

fn strip_v3_tool_thinking_fields_from_json_at_resp03(value: &mut Value) {
    match value {
        Value::Object(object) => {
            let is_gemini = v3_is_gemini_tool_call_object_at_resp03(object);
            strip_v3_tool_thinking_fields_from_object_at_resp03(object);
            if is_gemini {
                return;
            }
            if let Some(function) = object.get_mut("function") {
                strip_v3_tool_thinking_fields_from_json_at_resp03(function);
            }
            for (key, child) in object.iter_mut() {
                if matches!(
                    key.as_str(),
                    "arguments" | "input" | "parameters" | "args" | "function"
                ) {
                    continue;
                }
                strip_v3_tool_thinking_fields_from_json_at_resp03(child);
            }
        }
        Value::Array(values) => {
            for child in values {
                strip_v3_tool_thinking_fields_from_json_at_resp03(child);
            }
        }
        Value::String(_) | Value::Null | Value::Bool(_) | Value::Number(_) => {}
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct V3HubRespChatProcess03Governed {
    pub(crate) previous: V3HubRespInbound02Normalized,
    pub(crate) terminality: V3HubResponseTerminality,
    pub(crate) tool_calls: Vec<V3HubResponseToolCall>,
}

pub fn build_v3_hub_resp_chat_process_03_from_v3_hub_resp_inbound_02(
    input: V3HubRespInbound02Normalized,
) -> V3HubRespChatProcess03Governed {
    V3HubRespChatProcess03Governed {
        previous: input,
        terminality: V3HubResponseTerminality::Terminal,
        tool_calls: Vec::new(),
    }
}

/// 递归剥离 responses canonical 响应中的 `encrypted_content` 字段。
/// `retain_response_cipher` 由请求侧 VR 路由决策算好并写入 profile：仅当目标是 gpt
/// 模型**且该模型只有单一 provider 候选**时才为 true（Codex 客户端需要自己的密文
/// 重建 reasoning 历史）；其余情况一律剥离——非 gpt provider（deepseek 网关等）响应
/// 的 reasoning 条目只允许携带明文（summary/content/text），任何位置的密文字段都在
/// 进入下游投影前删除。响应侧只消费该标记，不重复判定。
fn strip_v3_resp03_encrypted_reasoning_content(
    mut input: V3HubRespInbound02Normalized,
    _retain_response_cipher: bool,
) -> V3HubRespInbound02Normalized {
    // Anthropic signature 是否保留只由 raw provider source witness 决定；
    // 不根据密文文本形状猜测协议来源，也不被唯一 GPT 候选例外绕过。
    // Chat Process 响应阶段一律丢弃 encrypted_content，避免跨 provider 密文泄漏。
    let source_provider_protocol = input.provider_raw().source_provider_protocol;
    if !resp03_payload_contains(input.provider_payload(), &|key, value| {
        key == "encrypted_content" || value.as_str() == Some("encrypted_content")
    }) {
        return input;
    }
    let payload = std::sync::Arc::make_mut(&mut input.previous.previous.payload.0);
    match source_provider_protocol {
        // Anthropic signature 由 typed raw source witness 保留；始终清理。
        V3HubProviderWireProtocol::Anthropic => {
            routecodex_v3_provider_responses::apply_v3_response_cipher_policy(payload, false, true);
        }
        // Responses wire：Chat Process 响应一律剥离非工具密文。
        V3HubProviderWireProtocol::Responses => {
            routecodex_v3_provider_responses::apply_v3_response_cipher_policy(
                payload, false, false,
            );
        }
        // Chat wire 的 reasoning 业务形状必须存活（b878f6c 契约）；只清理本地密文。
        V3HubProviderWireProtocol::OpenAiChat | V3HubProviderWireProtocol::Gemini => {
            routecodex_v3_provider_responses::apply_v3_chat_reasoning_cipher_policy(payload, false);
        }
    }
    input
}

impl V3HubRespChatProcess03Governed {
    pub(crate) fn provider_payload(&self) -> &Value {
        self.previous.provider_payload().as_ref()
    }

    pub fn finalized_payload(&self) -> &Value {
        self.provider_payload()
    }

    pub(crate) fn provider_raw(&self) -> &V3ProviderRespInbound01Raw {
        self.previous.provider_raw()
    }

    pub fn terminality(&self) -> V3HubResponseTerminality {
        self.terminality
    }

    pub fn tool_call_count(&self) -> usize {
        self.tool_calls.len()
    }

    pub fn tool_call_kinds(&self) -> Vec<V3HubRelayToolKind> {
        self.tool_calls
            .iter()
            .map(|tool_call| tool_call.kind)
            .collect()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct V3HubRespChatProcess03Outcome {
    data: V3HubRespChatProcess03Governed,
}

impl V3HubRespChatProcess03Outcome {
    pub fn into_governed(self) -> V3HubRespChatProcess03Governed {
        self.data
    }
}

impl Deref for V3HubRespChatProcess03Outcome {
    type Target = V3HubRespChatProcess03Governed;

    fn deref(&self) -> &Self::Target {
        &self.data
    }
}

/// Source-explicit non-empty summary fact for refill gating.
///
/// Provenance contract: only a provider-mapped explicit summary field counts.
/// The fact is recognized in the two provider-native shapes that the runtime
/// reads before governance:
/// - Responses canonical: `output[]` items of type `reasoning` whose `summary[]`
///   entries carry a non-empty `text`.
/// - OpenAI Chat native: `choices[].message.reasoning.summary[]` entries with a
///   non-empty `text`.
///
/// RCC-synthesized reasoning content, ordinary assistant body text
/// (`output_text`, `content[].text`, `reasoning_content`, provider `thinking`),
/// native full-reasoning `reasoning.content`, and request-side summary policy
/// never count.
pub(crate) fn has_v3_source_explicit_nonempty_summary(payload: &Value) -> bool {
    has_responses_source_explicit_summary(payload)
        || has_openai_chat_source_explicit_summary(payload)
}

fn has_nonempty_summary_text(summaries: Option<&Value>) -> bool {
    summaries
        .and_then(Value::as_array)
        .map(|summaries| {
            summaries.iter().any(|summary| {
                summary
                    .get("text")
                    .and_then(Value::as_str)
                    .map(|text| !text.trim().is_empty())
                    .unwrap_or(false)
            })
        })
        .unwrap_or(false)
}

fn has_responses_source_explicit_summary(payload: &Value) -> bool {
    payload
        .get("output")
        .and_then(Value::as_array)
        .map(|items| {
            items.iter().any(|item| {
                item.get("type").and_then(Value::as_str) == Some("reasoning")
                    && has_nonempty_summary_text(item.get("summary"))
            })
        })
        .unwrap_or(false)
}

fn has_openai_chat_source_explicit_summary(payload: &Value) -> bool {
    payload
        .get("choices")
        .and_then(Value::as_array)
        .map(|choices| {
            choices.iter().any(|choice| {
                let reasoning = choice
                    .get("message")
                    .and_then(|message| message.get("reasoning"));
                // Only the explicit `summary` field counts. Native full
                // reasoning (`reasoning.content`), `reasoning_content` and
                // `reasoning_text` are not summaries.
                has_nonempty_summary_text(reasoning.and_then(|reasoning| reasoning.get("summary")))
            })
        })
        .unwrap_or(false)
}

/// The single shared refill policy for Direct-registered hooks and Relay.
/// Contract: no governed tool call AND no source-explicit non-empty summary AND
/// a remaining consecutive-refill budget ask for one more execution. A real
/// error never reaches this decision (it is handled by the Error chain first).
/// 0 disables refill; N allows at most N new executions beyond the original.
pub(crate) fn decide_v3_chat_process_refill(
    tool_calls: &[V3HubResponseToolCall],
    has_source_summary: bool,
    response_completed: bool,
    refill_used: u32,
    max_consecutive_refills: u32,
) -> V3ChatProcessRefillDisposition {
    if !response_completed
        || !tool_calls.is_empty()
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
    pub(crate) tool_calls: Vec<V3HubResponseToolCall>,
    /// Source-explicit non-empty summary captured BEFORE governance could
    /// synthesize RCC reasoning summary content.
    pub(crate) has_source_summary: bool,
}

/// Build the standard continuation request for one refill execution.
///
/// The original payload is cloned and every unrelated field is kept verbatim
/// (model, instructions, tools, tool_choice, reasoning, parallel tool calls and
/// unknown business extensions). The entry protocol decides which field carries
/// the conversation history: `messages` for Chat and Anthropic, `input` for
/// Responses, `contents` for Gemini. That is the same field the next execution's
/// inbound canonicalization reads, so the appended history actually becomes the
/// next provider request. Each collected business item of the just-finished
/// execution is appended as an assistant turn; a provider-origin reasoning item
/// with real identity and opaque continuation material is appended verbatim
/// because the target protocol can express it, while RCC-synthesized reasoning
/// is not replayable source material and is omitted. The refill instruction is
/// appended as a new user turn. No counter, state or control field ever enters
/// the payload.
pub(crate) fn build_v3_chat_process_refill_continuation_request(
    entry_protocol: V3HubEntryProtocol,
    original_request_payload: &Value,
    current_execution_finalized_response: &Value,
) -> Result<Value, String> {
    let mut payload = original_request_payload.clone();
    let Some(payload_object) = payload.as_object_mut() else {
        return Err("refill continuation requires an object request payload".to_string());
    };
    // Inbound canonicalization owns the representation decision, including the
    // Responses entry that carries the Chat shape. Ask it instead of sniffing
    // field names: extending a field the next execution will not read leaves
    // the provider request unchanged, and writing a second history form makes
    // canonicalization fail on conflicting histories.
    let history_field = super::req_inbound_02_normalized::v3_hub_inbound_history_field(
        entry_protocol,
        original_request_payload,
    );
    // `ResponsesDual` means the request carried both `input` and a `messages`
    // twin. Which side owns the history is not decidable from field presence:
    // inbound merges the decoded `input` with the twin, and the merge is a
    // single complete history that carries business extensions contributed by
    // either side (for example a provider-origin reasoning id and encrypted
    // content on the input side, or a `routecodex_chat_extension` carried only
    // by the messages twin). Use that accepted merged history when inbound
    // accepts it. When the twins are not equivalent (the Responses Direct
    // entry decodes `input` only and never merges), keep `input` as the single
    // owner and drop the derived twin; extending one raw field while the
    // other still exists would make the next inbound reject the request.
    let mut use_messages_history =
        history_field == super::req_inbound_02_normalized::V3HubInboundHistoryField::Messages;
    if history_field == super::req_inbound_02_normalized::V3HubInboundHistoryField::ResponsesDual {
        match super::req_inbound_02_normalized::v3_hub_responses_accepted_chat_contribution(
            original_request_payload,
        ) {
            Ok(contribution) => {
                payload_object.remove("input");
                payload_object.insert("messages".to_string(), Value::Array(contribution.messages));
                // The decoded `input` can lift tool declarations that only its
                // items carry (for example `additional_tools`) into the
                // canonical tool set, with the same refresh priority a root
                // declaration has for the next execution. Dropping `input`
                // must not drop that contribution.
                if let Some(tools) = contribution.tools {
                    payload_object.insert("tools".to_string(), tools);
                }
                use_messages_history = true;
            }
            Err(_) => {
                payload_object.remove("messages");
            }
        }
    }
    if use_messages_history {
        let messages = payload_object
            .get_mut("messages")
            .and_then(Value::as_array_mut)
            .ok_or_else(|| "refill continuation messages must be an array".to_string())?;
        // Fold same-turn provider reasoning and assistant content exactly like
        // the inbound Responses->Chat canonicalizer. A standalone reasoning
        // carrier row would otherwise project an extra empty assistant message
        // and split one assistant turn into several messages.
        let mut pending_tool_message_index: Option<usize> = None;
        let mut pending_tool_adjacent_deferred_messages: Vec<Value> = Vec::new();
        let mut turn_assistant_tail_index: Option<usize> = None;
        for item in
            collect_v3_chat_process_business_output_items(current_execution_finalized_response)
                .into_iter()
                .map(v3_chat_process_refill_history_item)
        {
            match item.get("type").and_then(Value::as_str) {
                Some("message") => {
                    let message = crate::hub_v1::
                        build_v3_chat_assistant_message_from_responses_output_item(&item)
                        .map_err(|error| {
                            format!(
                                "refill continuation cannot convert a business Responses message to a Chat assistant message: {error}"
                            )
                        })?;
                    crate::hub_v1::responses_openai_codec::
                        append_v3_openai_chat_message_preserving_tool_adjacency(
                            messages,
                            &mut pending_tool_message_index,
                            &mut pending_tool_adjacent_deferred_messages,
                            message,
                            turn_assistant_tail_index,
                        )?;
                    turn_assistant_tail_index = Some(messages.len() - 1);
                }
                // A provider-origin reasoning item carries the real `id` and
                // opaque fields such as `encrypted_content`. RCC-synthesized
                // reasoning (`rcc_reason_*`) has no provider identity and must
                // not be replayed as if it were source material.
                Some("reasoning")
                    if item
                        .get("id")
                        .and_then(Value::as_str)
                        .is_some_and(|id| {
                            !id.trim().is_empty() && !id.starts_with("rcc_reason_")
                        }) =>
                {
                    if let Some(message) = crate::hub_v1::
                        build_v3_chat_assistant_reasoning_message_from_responses_output_item(
                            &item,
                        )
                    {
                        crate::hub_v1::responses_openai_codec::
                            append_v3_openai_chat_message_preserving_tool_adjacency(
                                messages,
                                &mut pending_tool_message_index,
                                &mut pending_tool_adjacent_deferred_messages,
                                message,
                                turn_assistant_tail_index,
                            )?;
                        turn_assistant_tail_index = Some(messages.len() - 1);
                    }
                }
                _ => {}
            }
        }
        messages.extend(std::mem::take(&mut pending_tool_adjacent_deferred_messages));
        messages.push(json!({
            "role": "user",
            "content": V3_CHAT_PROCESS_REFILL_INSTRUCTION,
        }));
        return Ok(payload);
    }
    // A Gemini client request carries its history under `contents`, and the
    // Gemini inbound canonicalization rebuilds `messages` from `contents`
    // only. The continuation must therefore extend that same representation;
    // writing `input` here would leave the next provider request identical to
    // the first one, without the answer and without the instruction.
    if history_field == super::req_inbound_02_normalized::V3HubInboundHistoryField::Contents {
        let contents = payload_object
            .get_mut("contents")
            .and_then(Value::as_array_mut)
            .ok_or_else(|| "refill continuation contents must be an array".to_string())?;
        let mut model_parts: Vec<Value> = Vec::new();
        for item in
            collect_v3_chat_process_business_output_items(current_execution_finalized_response)
                .into_iter()
                .map(v3_chat_process_refill_history_item)
        {
            // Refill only runs when the round produced no real tool call, so
            // the replayable business content is the assistant message parts.
            if item.get("type").and_then(Value::as_str) != Some("message") {
                continue;
            }
            model_parts.extend(v3_chat_process_refill_gemini_parts(&item));
        }
        if !model_parts.is_empty() {
            contents.push(json!({"role": "model", "parts": model_parts}));
        }
        contents.push(json!({
            "role": "user",
            "parts": [{"text": V3_CHAT_PROCESS_REFILL_INSTRUCTION}],
        }));
        return Ok(payload);
    }
    let mut input = match payload_object.get("input") {
        Some(Value::Array(_)) => payload_object
            .get("input")
            .cloned()
            .unwrap_or_else(|| Value::Array(Vec::new())),
        Some(Value::String(text)) => json!([{
            "type": "message",
            "role": "user",
            "content": [{"type": "input_text", "text": text}],
        }]),
        None => Value::Array(Vec::new()),
        Some(_) => {
            return Err("refill continuation input must be a string or an input array".to_string())
        }
    };
    let input_array = input
        .as_array_mut()
        .ok_or_else(|| "refill continuation input must normalize to an array".to_string())?;
    for item in collect_v3_chat_process_business_output_items(current_execution_finalized_response)
        .into_iter()
        .map(v3_chat_process_refill_history_item)
    {
        let Some(item_type) = item.get("type").and_then(Value::as_str) else {
            continue;
        };
        if item_type != "message" {
            // A provider-origin reasoning item carries the real `id` and
            // opaque fields such as `encrypted_content`, so it is valid
            // continuation input for the target protocol. RCC-synthesized
            // reasoning (`rcc_reason_*`) has no provider identity and must not
            // be replayed as if it were source material. Tool calls stay out:
            // their result belongs to the client's next turn, not to this
            // message-only continuation.
            let provider_origin_id = item
                .get("id")
                .and_then(Value::as_str)
                .filter(|id| !id.trim().is_empty() && !id.starts_with("rcc_reason_"));
            if item_type == "reasoning" && provider_origin_id.is_some() {
                input_array.push(item.clone());
            }
            continue;
        }
        let Some(content) = item
            .get("content")
            .filter(|value| value.is_array())
            .cloned()
        else {
            continue;
        };
        input_array.push(json!({
            "type": "message",
            "role": "assistant",
            "content": content,
        }));
    }
    input_array.push(json!({
        "type": "message",
        "role": "user",
        "content": [{"type": "input_text", "text": V3_CHAT_PROCESS_REFILL_INSTRUCTION}],
    }));
    payload_object.insert("input".to_string(), input);
    Ok(payload)
}

/// Native Gemini business parts the governed projection keeps verbatim.
const V3_GEMINI_NATIVE_PART_KEYS: [&str; 4] = [
    "inlineData",
    "fileData",
    "executableCode",
    "codeExecutionResult",
];

/// Project one governed business message into representable Gemini `Parts`.
///
/// Governance keeps the provider's parts and only adds canonical framing: a
/// text part arrives as `output_text` while still carrying its native siblings
/// (for example `thoughtSignature`), and a native part such as `inlineData`
/// arrives verbatim. Only the canonical framing field is removed. Dropping the
/// native parts would silently shrink the continuation history of a round that
/// delivered multimodal business content, and an empty text part is not a valid
/// Gemini Part.
fn v3_chat_process_refill_gemini_parts(business_message: &Value) -> Vec<Value> {
    let mut parts = Vec::new();
    for part in business_message
        .get("content")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let Some(row) = part.as_object() else {
            continue;
        };
        if matches!(
            row.get("type").and_then(Value::as_str),
            Some("output_text" | "text")
        ) {
            let text = row.get("text").and_then(Value::as_str).unwrap_or("");
            if text.is_empty() {
                // A sibling native part in the same message still carries the
                // real business content, so skip only this empty Part.
                continue;
            }
            let mut part = row.clone();
            part.remove("type");
            parts.push(Value::Object(part));
            continue;
        }
        if V3_GEMINI_NATIVE_PART_KEYS
            .iter()
            .any(|key| row.contains_key(*key))
        {
            parts.push(part.clone());
        }
    }
    parts
}

/// Collect the business output items of one execution response, in order.
///
/// Every item shape is kept verbatim, including reasoning items: an earlier
/// round's reasoning is real business content that the final standard result
/// must still carry. Only the continuation *request* replays messages (see
/// `build_v3_chat_process_refill_continuation_request`), because a provider
/// regenerates its own reasoning for the next round and cannot accept an
/// invented reasoning item without source identity.
pub(crate) fn collect_v3_chat_process_business_output_items(
    finalized_response: &Value,
) -> Vec<Value> {
    finalized_response
        .get("output")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

/// Fold one round's business item into the assistant-message shape the
/// continuation replay reads.
///
/// A canonical shape can carry assistant text as a bare `output_text` item:
/// that is what the OpenAI Chat provider canonicalization produces for
/// `message.content`, and the same row the Responses, Gemini and Anthropic
/// canonical shapes wrap inside a `message` item's `content`. The replay folds
/// assistant business content from `message` items, so leaving the bare form
/// untouched silently drops the answer that the next round has to continue.
/// Normalizing here keeps that rule in its single owner rather than teaching
/// every history branch a second item shape.
fn v3_chat_process_refill_history_item(item: Value) -> Value {
    match item.get("type").and_then(Value::as_str) {
        Some("output_text") => json!({
            "type": "message",
            "role": "assistant",
            "content": [item],
        }),
        _ => item,
    }
}

/// Fold prior-round business items and the summed usage into this execution's
/// governed payload, before it is projected to the client protocol.
///
/// Only a refill round calls this: the continuation decision already proved
/// this execution produced no real tool call, so prior rounds carry message
/// business content only. The last execution stays authoritative for its own
/// item order, status and terminal fields; prior items only extend the front of
/// `output`.
pub(crate) fn apply_v3_chat_process_refill_accumulation(
    finalized_response: &mut Value,
    accumulated_items: &[Value],
    accumulated_usage: Option<&V3RuntimeUsageSummary>,
) {
    if accumulated_items.is_empty() {
        return;
    }
    // The delivered total must cover every round, so the final execution's own
    // usage is folded in here before write-back.
    let mut total = accumulated_usage.cloned();
    accumulate_v3_chat_process_refill_usage(
        &mut total,
        super::responses_relay_runtime::extract_v3_runtime_usage_summary(finalized_response),
    );
    merge_v3_chat_process_refill_output_items(finalized_response, accumulated_items);
    if let Some(total) = total.as_ref() {
        write_v3_chat_process_refill_usage(finalized_response, total);
    }
}

/// Merge prior-round business items in front of the last execution's output.
///
/// The last execution stays authoritative for its own item order, ids, status
/// and terminal fields; accumulated items only extend the front of `output`.
/// A missing or non-array `output` is left untouched.
pub(crate) fn merge_v3_chat_process_refill_output_items(
    finalized_response: &mut Value,
    accumulated: &[Value],
) {
    let Some(output) = finalized_response
        .get_mut("output")
        .and_then(Value::as_array_mut)
    else {
        return;
    };
    if accumulated.is_empty() {
        return;
    }
    let existing = std::mem::take(output);
    output.extend(accumulated.iter().cloned());
    output.extend(existing);
    rebase_v3_chat_process_refill_candidate_output_indices(finalized_response, accumulated.len());
}

/// Keep the native Gemini candidate association valid after the merge.
///
/// A Gemini provider response records which `output` positions each candidate
/// produced (`gemini_candidate_outcomes[].output_indices`), and the native
/// Gemini client projection emits business content by following those
/// positions. Prepending prior rounds therefore has two consequences: every
/// index of this round moves past the prepended prefix, and the prefix itself
/// must stay reachable or the earlier rounds would never reach the client.
/// The prefix joins the first candidate, which is the candidate a Gemini
/// client reads as the answer.
fn rebase_v3_chat_process_refill_candidate_output_indices(
    finalized_response: &mut Value,
    prepended: usize,
) {
    if prepended == 0 {
        return;
    }
    let Some(outcomes) = finalized_response
        .get_mut("gemini_candidate_outcomes")
        .and_then(Value::as_array_mut)
    else {
        return;
    };
    for (position, outcome) in outcomes.iter_mut().enumerate() {
        let Some(indices) = outcome
            .get_mut("output_indices")
            .and_then(Value::as_array_mut)
        else {
            continue;
        };
        let mut rebased: Vec<Value> = if position == 0 {
            (0..prepended).map(|index| json!(index)).collect()
        } else {
            Vec::new()
        };
        rebased.extend(indices.iter().filter_map(|index| {
            index
                .as_u64()
                .map(|value| json!(value as usize + prepended))
        }));
        *indices = rebased;
    }
}

/// Accumulate one completed refill round's usage into the running summary.
///
/// Missing stays missing: a field absent in any merged round becomes `None`
/// and is never fabricated as 0.
///
/// `None` therefore never means "the chain has no usage": it only means no
/// completed round has been merged yet. A round that completed with no usage
/// evidence at all still marks the chain as observed, so a later round's
/// numbers cannot be read as the whole chain's totals.
pub(crate) fn accumulate_v3_chat_process_refill_usage(
    accumulated: &mut Option<V3RuntimeUsageSummary>,
    round: Option<V3RuntimeUsageSummary>,
) {
    let Some(round) = round else {
        // One completed round was observed and carried no usage evidence: every
        // field is unknown for the chain. Keeping `Some(default)` records that
        // fact instead of leaving the state indistinguishable from "not
        // started", which would let the next round be adopted as round one.
        *accumulated = Some(V3RuntimeUsageSummary::default());
        return;
    };
    let Some(accumulated) = accumulated.as_mut() else {
        *accumulated = Some(round);
        return;
    };
    for (current, value) in [
        (&mut accumulated.input_tokens, round.input_tokens),
        (&mut accumulated.output_tokens, round.output_tokens),
        (&mut accumulated.total_tokens, round.total_tokens),
        (&mut accumulated.cached_tokens, round.cached_tokens),
        (
            &mut accumulated.cache_read_input_tokens,
            round.cache_read_input_tokens,
        ),
        (
            &mut accumulated.cache_creation_input_tokens,
            round.cache_creation_input_tokens,
        ),
    ] {
        *current = match (*current, value) {
            (Some(current), Some(value)) => Some(current.saturating_add(value)),
            _ => None,
        };
    }
}

/// Write an accumulated usage summary into a finalized response.
///
/// Only fields that are actually `Some` are written. The object is rebuilt from
/// the accumulated evidence so a field missing in any round never reappears
/// from the last round's usage.
pub(crate) fn write_v3_chat_process_refill_usage(
    finalized_response: &mut Value,
    usage: &V3RuntimeUsageSummary,
) {
    let Some(response_object) = finalized_response.as_object_mut() else {
        return;
    };
    let mut usage_object = Map::new();
    if let Some(value) = usage.input_tokens {
        usage_object.insert("input_tokens".to_string(), Value::from(value));
    }
    if let Some(value) = usage.output_tokens {
        usage_object.insert("output_tokens".to_string(), Value::from(value));
    }
    if let Some(value) = usage.total_tokens {
        usage_object.insert("total_tokens".to_string(), Value::from(value));
    }
    if let Some(value) = usage.cached_tokens {
        usage_object.insert(
            "input_tokens_details".to_string(),
            json!({"cached_tokens": value}),
        );
    }
    if let Some(value) = usage.cache_read_input_tokens {
        usage_object.insert("cache_read_input_tokens".to_string(), Value::from(value));
    }
    if let Some(value) = usage.cache_creation_input_tokens {
        usage_object.insert(
            "cache_creation_input_tokens".to_string(),
            Value::from(value),
        );
    }
    if usage_object.is_empty() {
        // No observed field: keep usage absent rather than fabricating 0s.
        response_object.remove("usage");
    } else {
        response_object.insert("usage".to_string(), Value::Object(usage_object));
    }
}

/// Exact-attempt tool declaration view consumed by the Relay serialized-tool
/// harvest. It is built only from the request-local namespace registry and its
/// bound wire inverse; it never reads response text, metadata or logs.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct V3RelaySerializedToolIdentity {
    namespace: Option<String>,
    leaf: String,
    kind: ToolMarkupKind,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub(crate) struct V3HubRelaySerializedToolContext {
    declarations: ToolMarkupDeclarations,
    identities: HashMap<String, V3RelaySerializedToolIdentity>,
}

fn relay_declared_parameter_kinds(source: &Value) -> HashMap<String, ToolMarkupParamKind> {
    source
        .get("parameters")
        .or_else(|| source.pointer("/function/parameters"))
        .and_then(|parameters| parameters.get("properties"))
        .and_then(Value::as_object)
        .map(|properties| {
            properties
                .iter()
                .filter_map(|(name, schema)| {
                    schema
                        .get("type")
                        .and_then(Value::as_str)
                        .map(|kind| (name.clone(), ToolMarkupParamKind::declared(kind)))
                })
                .collect()
        })
        .unwrap_or_default()
}

impl V3HubRelaySerializedToolContext {
    /// Build the parser declaration view and exact wire-name identity from the
    /// request-local registry. Duplicate keys are dropped rather than guessed.
    pub(crate) fn from_registry(
        registry: &provider_compat_core::namespace_tools::NamespaceToolIdentityRegistry,
    ) -> Self {
        let inverse = registry.restore_identities();
        let mut context = Self::default();
        let mut ambiguous: HashSet<String> = HashSet::new();
        for identity in registry.identities() {
            let namespace = identity
                .is_namespaced()
                .then(|| identity.client_namespace());
            let resolved = V3RelaySerializedToolIdentity {
                namespace: namespace.clone(),
                leaf: identity.leaf_name.clone(),
                kind: match identity.kind {
                    provider_compat_core::namespace_tools::ToolKind::Function => {
                        ToolMarkupKind::Function
                    }
                    provider_compat_core::namespace_tools::ToolKind::Custom => {
                        ToolMarkupKind::Custom
                    }
                },
            };
            let declaration = ToolMarkupIdentity {
                kind: resolved.kind,
                parameter_kinds: relay_declared_parameter_kinds(&identity.source),
            };
            let keys = std::iter::once(identity.actual_wire_name.clone())
                .chain(std::iter::once(identity.leaf_name.clone()))
                .chain(
                    inverse
                        .iter()
                        .filter(|(_, (ns, leaf))| {
                            leaf == &identity.leaf_name
                                && Some(ns.as_str()) == namespace.as_deref().or(Some(""))
                        })
                        .map(|(wire, _)| wire.clone()),
                );
            for key in keys {
                if context
                    .identities
                    .get(&key)
                    .is_some_and(|old| old != &resolved)
                {
                    ambiguous.insert(key.clone());
                }
                context.identities.insert(key.clone(), resolved.clone());
                context.declarations.insert(key, declaration.clone());
            }
        }
        for name in ambiguous {
            context.identities.remove(&name);
            context.declarations.remove(&name);
        }
        context
    }

    fn identity(&self, wire_name: &str) -> Option<&V3RelaySerializedToolIdentity> {
        self.identities.get(wire_name)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct V3HubRelayResponseHookProfile {
    /// 请求侧 VR 路由决策时算好的"该请求是否保留响应密文"标记：仅当目标是 gpt 模型
    /// **且该模型只有单一 provider 候选**时，响应里的 `encrypted_content` 才原样透传给
    /// Codex 客户端（客户端用自己的密文重建 reasoning 历史）；其余情况 Resp03 一律剥离。
    /// 默认 false（剥离），响应侧只消费该结果，不重复判定。
    retain_response_cipher: bool,
    tool_thinking: bool,
    tool_thinking_original_custom_tool_names: BTreeSet<String>,
    serialized_tool_context: V3HubRelaySerializedToolContext,
    complete_provider_attempt: bool,
}

impl V3HubRelayResponseHookProfile {
    pub fn empty() -> Self {
        Self {
            retain_response_cipher: false,
            tool_thinking: false,
            tool_thinking_original_custom_tool_names: BTreeSet::new(),
            serialized_tool_context: V3HubRelaySerializedToolContext::default(),
            complete_provider_attempt: false,
        }
    }

    pub(crate) fn with_serialized_tool_context(
        mut self,
        context: V3HubRelaySerializedToolContext,
    ) -> Self {
        self.serialized_tool_context = context;
        self
    }

    fn serialized_tool_context(&self) -> &V3HubRelaySerializedToolContext {
        &self.serialized_tool_context
    }

    pub(crate) fn with_complete_provider_attempt(mut self, complete: bool) -> Self {
        self.complete_provider_attempt = complete;
        self
    }

    /// 请求侧 VR 路由决策写入的"保留响应密文"标记；响应侧只消费，不重复判定。
    pub fn with_retain_response_cipher(mut self, retain: bool) -> Self {
        self.retain_response_cipher = retain;
        self
    }

    pub fn retain_response_cipher(&self) -> bool {
        self.retain_response_cipher
    }

    pub fn with_tool_thinking_enabled(mut self, enabled: bool) -> Self {
        self.tool_thinking = enabled;
        self
    }

    pub fn tool_thinking_enabled(&self) -> bool {
        self.tool_thinking
    }

    pub(crate) fn with_tool_thinking_turn_context(
        mut self,
        context: &super::tool_thinking_hooks::V3ToolThinkingTurnContext,
    ) -> Self {
        self.tool_thinking_original_custom_tool_names = context
            .original_custom_tool_names()
            .cloned()
            .unwrap_or_default();
        self
    }

    pub(crate) fn tool_thinking_original_custom_tool_names(&self) -> &BTreeSet<String> {
        &self.tool_thinking_original_custom_tool_names
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum V3HubRelayResponseError {
    #[error("Relay response hook received a non-Relay response")]
    ExecutionModeNotRelay,
    #[error("provider response must be an object")]
    ProviderResponseNotObject,
    #[error("provider response output must be an array")]
    ProviderResponseOutputNotArray,
    #[error("malformed tool call at output index {index}: {reason}")]
    MalformedToolCall { index: usize, reason: &'static str },
    #[error("provider response status is required")]
    MissingStatus,
    #[error("unsupported provider response status: {status}")]
    UnsupportedStatus { status: String },
    #[error("{protocol} provider response is malformed at Resp03: {reason}")]
    ProviderProtocolResponseMalformed {
        protocol: &'static str,
        reason: &'static str,
    },
    #[error("provider response compat failed: {reason}")]
    ProviderCompatFailed { reason: String },
    #[error("provider response contained no deliverable business content after Relay governance")]
    GovernedAttemptEmpty,
    #[error("provider response contains a recognized incomplete tool invocation")]
    UnharvestableToolMarkup,
}

type V3NormalizeHookFn = fn(
    V3ProviderRespInbound01Raw,
    Option<&Value>,
    Option<&str>,
) -> Result<V3HubRespInbound02Normalized, V3HubRelayResponseError>;
type V3CompleteChatSseHookFn =
    fn(
        &[Vec<u8>],
        Option<usize>,
        &V3HubRelaySerializedToolContext,
    ) -> Result<Option<(Vec<Vec<u8>>, usize)>, super::V3RelayCompleteResponseError>;

#[derive(Debug, Clone, Copy)]
pub struct V3HubRelayResponseHookRegistry {
    normalize: V3NormalizeHookFn,
    govern: fn(
        V3HubRespInbound02Normalized,
        &V3HubRelayResponseHookProfile,
    ) -> Result<V3HubRespChatProcess03Outcome, V3HubRelayResponseError>,
    typed_sse_catalog: V3RelaySseHookCatalog,
    complete_chat_sse: V3CompleteChatSseHookFn,
}

impl V3HubRelayResponseHookRegistry {
    pub fn normalize(
        &self,
        input: V3ProviderRespInbound01Raw,
    ) -> Result<V3HubRespInbound02Normalized, V3HubRelayResponseError> {
        self.normalize_with_context(input, None, None)
    }

    pub(crate) fn normalize_with_context(
        &self,
        input: V3ProviderRespInbound01Raw,
        chat_request: Option<&Value>,
        request_id: Option<&str>,
    ) -> Result<V3HubRespInbound02Normalized, V3HubRelayResponseError> {
        (self.normalize)(input, chat_request, request_id)
    }

    pub fn govern(
        &self,
        input: V3HubRespInbound02Normalized,
        profile: &V3HubRelayResponseHookProfile,
    ) -> Result<V3HubRespChatProcess03Outcome, V3HubRelayResponseError> {
        govern_v3_hub_relay_response_via_operator(input, profile, self.govern)
    }

    pub(crate) fn typed_sse_catalog(&self) -> V3RelaySseHookCatalog {
        self.typed_sse_catalog
    }

    pub(crate) fn govern_complete_chat_sse(
        &self,
        builder: &mut crate::execution_control::V3CommittedClientSseBuilder,
        namespace_registry: &provider_compat_core::namespace_tools::NamespaceToolIdentityRegistry,
    ) -> Result<(), super::V3RelayCompleteResponseError> {
        let source_terminal = builder.last_marked_terminal_frame_index();
        let context = V3HubRelaySerializedToolContext::from_registry(namespace_registry);
        builder.rewrite_complete_attempt(|frames| {
            (self.complete_chat_sse)(frames, source_terminal, &context)
        })
    }
}

pub fn compile_v3_hub_relay_response_hooks() -> V3HubRelayResponseHookRegistry {
    V3HubRelayResponseHookRegistry {
        normalize: normalize_v3_hub_relay_response,
        govern: govern_v3_hub_relay_response,
        typed_sse_catalog: V3RelaySseHookCatalog::new(),
        complete_chat_sse:
            super::resp_chat_process_complete_chat_sse::govern_complete_chat_sse_with_context,
    }
}

fn normalize_v3_hub_relay_response(
    input: V3ProviderRespInbound01Raw,
    chat_request: Option<&Value>,
    request_id: Option<&str>,
) -> Result<V3HubRespInbound02Normalized, V3HubRelayResponseError> {
    if input.execution != V3HubExecutionMode::Relay {
        return Err(V3HubRelayResponseError::ExecutionModeNotRelay);
    }
    if !input.payload.0.is_object() {
        return Err(V3HubRelayResponseError::ProviderResponseNotObject);
    }
    let compat =
        build_provider_resp_compat_02_from_v3_provider_resp_inbound_01(input).map_err(|error| {
            V3HubRelayResponseError::ProviderCompatFailed {
                reason: error.to_string(),
            }
        })?;
    build_v3_hub_resp_inbound_02_from_provider_resp_compat_02_with_chat_request_and_request_id(
        compat,
        chat_request,
        request_id,
    )
    .map_err(|error| V3HubRelayResponseError::ProviderCompatFailed { reason: error })
}

fn govern_v3_hub_relay_response(
    input: V3HubRespInbound02Normalized,
    profile: &V3HubRelayResponseHookProfile,
) -> Result<V3HubRespChatProcess03Outcome, V3HubRelayResponseError> {
    // 响应侧密文清理（运行时真路径）：消费请求侧 VR 路由决策写入的
    // retain_response_cipher 标记——仅 gpt 单 provider 保留，其余一律剥离。
    let input =
        strip_v3_resp03_encrypted_reasoning_content(input, profile.retain_response_cipher());
    let mut input = harvest_v3_think_blocks_at_resp03(input);
    let is_responses_protocol = input.semantic_protocol() == V3HubProviderWireProtocol::Responses;
    let identity_instructions = input
        .provider_payload()
        .get("instructions")
        .is_some_and(is_v3_provider_model_identity_instruction)
        || input
            .provider_payload()
            .pointer("/response/instructions")
            .is_some_and(is_v3_provider_model_identity_instruction);
    if is_responses_protocol && identity_instructions {
        scrub_v3_provider_model_identity_instructions(Arc::make_mut(input.provider_payload_mut()));
    }
    // ToolThinking response redaction only removes the registered auxiliary
    // fields. No observation or synthetic visible mirror is produced here.
    if profile.tool_thinking_enabled() {
        strip_v3_tool_thinking_fields_at_resp03(Arc::make_mut(input.provider_payload_mut()), true);
    }
    if profile.serialized_tool_context().identities.is_empty()
        && (profile.complete_provider_attempt
            || input.normalized_kind() == super::V3HubResponseNormalizedKind::Json)
    {
        govern_v3_relay_control_markers_at_resp03(&mut input)?;
    } else if !profile.serialized_tool_context().identities.is_empty() {
        tool_markup::govern(&mut input, profile.serialized_tool_context())?;
    }
    if profile.complete_provider_attempt && resp03_has_markup(input.provider_payload()) {
        tool_markup::govern_thinking(&mut input);
    }
    let governance = build_v3_resp03_protocol_governance(&input)?;
    let branch = inspect_v3_resp03_finish_reason(&input, &governance);
    let (input, governance) = match branch {
        V3Resp03FinishReasonBranch::ToolCall => {
            let mut input = project_v3_apply_patch_freeform_calls_at_resp03(input);
            restore_v3_tool_thinking_custom_calls_at_resp03(
                &mut input,
                profile.tool_thinking_original_custom_tool_names(),
            );
            let governance = build_v3_resp03_protocol_governance(&input)?;
            (input, governance)
        }
        V3Resp03FinishReasonBranch::Stop => {
            let governance = build_v3_resp03_protocol_governance(&input)?;
            (input, governance)
        }
        V3Resp03FinishReasonBranch::Other => (input, governance),
    };
    // Only the complete post-governance result authorizes client delivery.
    if profile.complete_provider_attempt
        && !super::v3_provider_attempt_has_deliverable_business_content(
            input.semantic_protocol(),
            input.provider_payload().as_ref(),
        )
    {
        return Err(V3HubRelayResponseError::GovernedAttemptEmpty);
    }
    let terminality = if governance.tool_calls.is_empty() {
        governance.status_terminality
    } else {
        V3HubResponseTerminality::NonTerminal
    };
    Ok(V3HubRespChatProcess03Outcome {
        data: V3HubRespChatProcess03Governed {
            previous: input,
            terminality,
            tool_calls: governance.tool_calls,
        },
    })
}

type V3HubRelayResponseGovernFn =
    fn(
        V3HubRespInbound02Normalized,
        &V3HubRelayResponseHookProfile,
    ) -> Result<V3HubRespChatProcess03Outcome, V3HubRelayResponseError>;

struct GovernChatResponseOperator {
    input: V3HubRespInbound02Normalized,
    profile: V3HubRelayResponseHookProfile,
    govern: V3HubRelayResponseGovernFn,
    side_output: Arc<Mutex<Option<GovernedResponseSideOutput>>>,
}

#[derive(Debug)]
enum GovernedResponseSideOutput {
    Complete(Box<V3HubRespChatProcess03Outcome>),
    Error(V3HubRelayResponseError),
}

impl GovernChatResponseOperator {
    fn new(
        input: V3HubRespInbound02Normalized,
        profile: &V3HubRelayResponseHookProfile,
        govern: V3HubRelayResponseGovernFn,
        side_output: Arc<Mutex<Option<GovernedResponseSideOutput>>>,
    ) -> Self {
        Self {
            input,
            profile: profile.clone(),
            govern,
            side_output,
        }
    }
}

impl Operator for GovernChatResponseOperator {
    fn name(&self) -> &'static str {
        "routecodex.v3.operation.govern_chat_response"
    }

    fn version(&self) -> &'static str {
        "1"
    }

    fn input_type(&self) -> ValueType {
        ValueType::Object
    }

    fn output_type(&self) -> ValueType {
        ValueType::Object
    }

    fn execute(&self, input: Value, _: &OperatorContext) -> Result<Value, String> {
        let mut captured = self.input.clone();
        *captured.provider_payload_mut() = Arc::new(input);
        match (self.govern)(captured, &self.profile) {
            Ok(governed) => {
                *self.side_output.lock().map_err(|_| {
                    "response governance side-output holder is poisoned".to_string()
                })? = Some(GovernedResponseSideOutput::Complete(Box::new(
                    governed.clone(),
                )));
                Ok(governed.finalized_payload().clone())
            }
            Err(error) => {
                let error_message = error.to_string();
                *self.side_output.lock().map_err(|_| {
                    "response governance side-output holder is poisoned".to_string()
                })? = Some(GovernedResponseSideOutput::Error(error));
                Err(error_message)
            }
        }
    }
}

fn govern_v3_hub_relay_response_via_operator(
    input: V3HubRespInbound02Normalized,
    profile: &V3HubRelayResponseHookProfile,
    govern: V3HubRelayResponseGovernFn,
) -> Result<V3HubRespChatProcess03Outcome, V3HubRelayResponseError> {
    // The typed fast path runs the same governance owner without converting the
    // shared payload through the owning-Value adapter when no policy requests it.
    if !profile.tool_thinking_enabled()
        && profile.serialized_tool_context().identities.is_empty()
        && profile
            .tool_thinking_original_custom_tool_names()
            .is_empty()
    {
        return govern(input, profile);
    }
    let side_output = Arc::new(Mutex::new(None));
    let operator =
        GovernChatResponseOperator::new(input.clone(), profile, govern, side_output.clone());
    let executed = run_v3_single_node_operator(
        V3OperationGraph::Response,
        "govern_chat_response",
        input.provider_payload().as_ref().clone(),
        operator,
    );
    let captured = side_output
        .lock()
        .map_err(|_| V3HubRelayResponseError::ProviderCompatFailed {
            reason: "response governance side-output holder is poisoned".to_string(),
        })?
        .take();
    resolve_governed_response_execution(executed, captured)
}

fn resolve_governed_response_execution(
    executed: Result<Value, OperationRunnerError>,
    captured: Option<GovernedResponseSideOutput>,
) -> Result<V3HubRespChatProcess03Outcome, V3HubRelayResponseError> {
    match (executed, captured) {
        (Err(_), Some(GovernedResponseSideOutput::Error(error))) => Err(error),
        (Err(runner_error), _) => Err(operation_runner_response_error(runner_error)),
        (Ok(executed), Some(GovernedResponseSideOutput::Complete(mut outcome))) => {
            *outcome.data.previous.provider_payload_mut() = Arc::new(executed);
            Ok(*outcome)
        }
        (Ok(_), Some(GovernedResponseSideOutput::Error(error))) => Err(error),
        (Ok(_), None) => Err(V3HubRelayResponseError::ProviderCompatFailed {
            reason: "response governance operator omitted typed side output".to_string(),
        }),
    }
}

fn operation_runner_response_error(error: OperationRunnerError) -> V3HubRelayResponseError {
    V3HubRelayResponseError::ProviderCompatFailed {
        reason: format!("canonical response governance failed: {error}"),
    }
}

fn restore_v3_tool_thinking_custom_calls_at_resp03(
    input: &mut V3HubRespInbound02Normalized,
    original_custom_tool_names: &BTreeSet<String>,
) {
    if original_custom_tool_names.is_empty() {
        return;
    }
    let payload = Arc::make_mut(input.provider_payload_mut());
    restore_v3_tool_thinking_custom_calls_in_payload_at_resp03(payload, original_custom_tool_names);
}

pub(crate) fn restore_v3_tool_thinking_custom_calls_in_payload_at_resp03(
    payload: &mut Value,
    original_custom_tool_names: &BTreeSet<String>,
) {
    if original_custom_tool_names.is_empty() {
        return;
    }
    if let Some(output) = payload.get_mut("output").and_then(Value::as_array_mut) {
        for item in output {
            let Some(row) = item.as_object_mut() else {
                continue;
            };
            if row.get("type").and_then(Value::as_str) != Some("function_call") {
                continue;
            }
            let Some(name) = row.get("name").and_then(Value::as_str) else {
                continue;
            };
            if !original_custom_tool_names.contains(name) {
                continue;
            }
            let Some(arguments) = row.get("arguments").and_then(Value::as_str) else {
                continue;
            };
            let Some((native_input, fields)) = parse_v3_custom_tool_wrapper_for_resp03(arguments)
            else {
                continue;
            };
            row.insert(
                "type".to_string(),
                Value::String("custom_tool_call".to_string()),
            );
            row.insert("input".to_string(), Value::String(native_input));
            row.remove("arguments");
            for (key, value) in fields {
                row.insert(key, value);
            }
        }
    }
    if let Some(choices) = payload.get_mut("choices").and_then(Value::as_array_mut) {
        for choice in choices {
            let Some(tool_calls) = choice
                .pointer_mut("/message/tool_calls")
                .and_then(Value::as_array_mut)
            else {
                continue;
            };
            for call in tool_calls {
                let Some(row) = call.as_object_mut() else {
                    continue;
                };
                let Some(function) = row.get_mut("function").and_then(Value::as_object_mut) else {
                    continue;
                };
                let Some(name) = function.get("name").and_then(Value::as_str) else {
                    continue;
                };
                if !original_custom_tool_names.contains(name) {
                    continue;
                }
                let Some(arguments) = function.get("arguments").and_then(Value::as_str) else {
                    continue;
                };
                let Some((native_input, _fields)) =
                    parse_v3_custom_tool_wrapper_for_resp03(arguments)
                else {
                    continue;
                };
                function.insert(
                    "arguments".to_string(),
                    Value::String(serde_json::json!({"input": native_input}).to_string()),
                );
            }
        }
    }
}

fn parse_v3_custom_tool_wrapper_for_resp03(
    arguments: &str,
) -> Option<(String, Vec<(String, Value)>)> {
    let Value::Object(wrapper) = parse_v3_resp03_unambiguous_object(arguments)? else {
        return None;
    };
    let native_input = recognized_v3_custom_tool_wrapper_input_at_resp03(&wrapper)?.to_owned();
    wrapper.get("reason")?.as_str()?;
    let fields = ["reason", "goal_alignment_confidence", "model_id"]
        .into_iter()
        .filter_map(|key| {
            wrapper
                .get(key)
                .cloned()
                .map(|value| (key.to_string(), value))
        })
        .collect();
    Some((native_input, fields))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum V3Resp03FinishReasonBranch {
    ToolCall,
    Stop,
    Other,
}

struct V3Resp03ProtocolGovernance {
    status_terminality: V3HubResponseTerminality,
    tool_calls: Vec<V3HubResponseToolCall>,
}

fn inspect_v3_resp03_finish_reason(
    input: &V3HubRespInbound02Normalized,
    governance: &V3Resp03ProtocolGovernance,
) -> V3Resp03FinishReasonBranch {
    if !governance.tool_calls.is_empty() || response_has_v3_resp03_tool_call_finish_reason(input) {
        return V3Resp03FinishReasonBranch::ToolCall;
    }
    if governance.status_terminality == V3HubResponseTerminality::Terminal
        && response_has_v3_resp03_stop_finish_reason(input)
    {
        return V3Resp03FinishReasonBranch::Stop;
    }
    V3Resp03FinishReasonBranch::Other
}

fn response_has_v3_resp03_tool_call_finish_reason(input: &V3HubRespInbound02Normalized) -> bool {
    response_v3_resp03_finish_reasons(input.provider_payload().as_ref())
        .iter()
        .any(|value| matches!(value.as_str(), "tool_calls" | "tool_call"))
}

fn response_has_v3_resp03_stop_finish_reason(input: &V3HubRespInbound02Normalized) -> bool {
    let finish_reasons = response_v3_resp03_finish_reasons(input.provider_payload().as_ref());
    if finish_reasons.is_empty() {
        return input
            .provider_payload()
            .get("status")
            .and_then(Value::as_str)
            == Some("completed");
    }
    finish_reasons.iter().any(|value| {
        matches!(
            value.as_str(),
            "stop" | "end_turn" | "complete" | "completed" | "STOP"
        )
    })
}

fn response_v3_resp03_finish_reasons(payload: &Value) -> Vec<String> {
    let mut values = Vec::new();
    for path in [
        &["finish_reason"][..],
        &["finishReason"][..],
        &["stop_reason"][..],
        &["stopReason"][..],
        &["response", "finish_reason"][..],
        &["response", "finishReason"][..],
        &["response", "stop_reason"][..],
        &["response", "stopReason"][..],
        &["choices", "0", "finish_reason"][..],
        &["candidates", "0", "finishReason"][..],
    ] {
        if let Some(value) = v3_resp03_string_path(payload, path) {
            values.push(value);
        }
    }
    values
}

fn v3_resp03_string_path(value: &Value, path: &[&str]) -> Option<String> {
    let mut current = value;
    for segment in path {
        if let Ok(index) = segment.parse::<usize>() {
            current = current.as_array()?.get(index)?;
        } else {
            current = current.as_object()?.get(*segment)?;
        }
    }
    current.as_str().map(str::to_owned)
}

fn build_v3_resp03_protocol_governance(
    input: &V3HubRespInbound02Normalized,
) -> Result<V3Resp03ProtocolGovernance, V3HubRelayResponseError> {
    match input.semantic_protocol() {
        V3HubProviderWireProtocol::Responses => {
            build_v3_responses_resp03_protocol_governance(input.provider_payload().as_ref())
        }
        V3HubProviderWireProtocol::OpenAiChat => {
            build_v3_openai_chat_resp03_protocol_governance(input.provider_payload().as_ref())
        }
        V3HubProviderWireProtocol::Gemini => build_v3_gemini_resp03_protocol_governance(
            input.provider_payload().as_ref(),
            input.provider_raw().transport_intent,
        ),
        V3HubProviderWireProtocol::Anthropic => {
            Err(V3HubRelayResponseError::ProviderProtocolResponseMalformed {
                protocol: "anthropic",
                reason: "Anthropic provider wire is not a Relay Chat Process response protocol",
            })
        }
    }
}

fn build_v3_responses_resp03_protocol_governance(
    payload: &Value,
) -> Result<V3Resp03ProtocolGovernance, V3HubRelayResponseError> {
    let object = payload
        .as_object()
        .ok_or(V3HubRelayResponseError::ProviderResponseNotObject)?;
    let output = match object.get("output") {
        Some(Value::Array(output)) => output.as_slice(),
        Some(_) => return Err(V3HubRelayResponseError::ProviderResponseOutputNotArray),
        None => &[],
    };
    let tool_calls = collect_v3_resp03_responses_tool_calls(output)?;
    let status = object
        .get("status")
        .and_then(Value::as_str)
        .ok_or(V3HubRelayResponseError::MissingStatus)?;
    let status_terminality = match status {
        "completed" | "incomplete" => V3HubResponseTerminality::Terminal,
        "requires_action" | "in_progress" | "queued" => V3HubResponseTerminality::NonTerminal,
        _ => {
            return Err(V3HubRelayResponseError::UnsupportedStatus {
                status: status.to_owned(),
            });
        }
    };
    Ok(V3Resp03ProtocolGovernance {
        status_terminality,
        tool_calls,
    })
}

fn collect_v3_resp03_responses_tool_calls(
    output: &[Value],
) -> Result<Vec<V3HubResponseToolCall>, V3HubRelayResponseError> {
    let mut tool_calls = Vec::new();
    for (index, item) in output.iter().enumerate() {
        let Some(item) = item.as_object() else {
            continue;
        };
        let kind = item.get("type").and_then(Value::as_str).unwrap_or_default();
        if !matches!(kind, "function_call" | "custom_tool_call" | "tool_call") {
            continue;
        }
        let call_id = item
            .get("call_id")
            .or_else(|| item.get("id"))
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .ok_or(V3HubRelayResponseError::MalformedToolCall {
                index,
                reason: "missing call_id/id",
            })?;
        let name = item
            .get("name")
            .and_then(Value::as_str)
            .or_else(|| {
                item.get("function")
                    .and_then(Value::as_object)
                    .and_then(|function| function.get("name"))
                    .and_then(Value::as_str)
            })
            .filter(|value| !value.is_empty())
            .ok_or(V3HubRelayResponseError::MalformedToolCall {
                index,
                reason: "missing name/function.name",
            })?;
        tool_calls.push(V3HubResponseToolCall {
            call_id: call_id.to_owned(),
            name: name.to_owned(),
            kind: classify_v3_hub_relay_tool_kind(kind, name),
        });
    }
    Ok(tool_calls)
}

fn build_v3_openai_chat_resp03_protocol_governance(
    payload: &Value,
) -> Result<V3Resp03ProtocolGovernance, V3HubRelayResponseError> {
    let choices = payload.get("choices").and_then(Value::as_array).ok_or(
        V3HubRelayResponseError::ProviderProtocolResponseMalformed {
            protocol: "openai_chat",
            reason: "choices must be an array",
        },
    )?;
    let mut output = Vec::new();
    for choice in choices {
        for call in choice
            .pointer("/message/tool_calls")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            output.push(json!({
                "type": "function_call",
                "call_id": call.get("id").cloned().unwrap_or(Value::Null),
                "name": call.pointer("/function/name").cloned().unwrap_or(Value::Null)
            }));
        }
    }
    Ok(V3Resp03ProtocolGovernance {
        status_terminality: V3HubResponseTerminality::Terminal,
        tool_calls: collect_v3_resp03_responses_tool_calls(&output)?,
    })
}

fn build_v3_gemini_resp03_protocol_governance(
    payload: &Value,
    transport_intent: V3HubTransportIntent,
) -> Result<V3Resp03ProtocolGovernance, V3HubRelayResponseError> {
    // Gemini may report a prompt-level block without creating any candidates.
    // Read that real business terminal without inventing an output container.
    if payload.get("candidates").is_none() && super::v3_gemini_prompt_feedback_is_terminal(payload)
    {
        return Ok(V3Resp03ProtocolGovernance {
            status_terminality: V3HubResponseTerminality::Terminal,
            tool_calls: Vec::new(),
        });
    }
    let candidates = payload.get("candidates").and_then(Value::as_array).ok_or(
        V3HubRelayResponseError::ProviderProtocolResponseMalformed {
            protocol: "gemini",
            reason: "candidates must be an array",
        },
    )?;
    let mut output = Vec::new();
    for candidate in candidates {
        for part in candidate
            .get("content")
            .and_then(|content| content.get("parts"))
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let Some(function_call) = part.get("functionCall") else {
                continue;
            };
            let name = function_call
                .get("name")
                .and_then(Value::as_str)
                .filter(|value| !value.is_empty())
                .ok_or(V3HubRelayResponseError::ProviderProtocolResponseMalformed {
                    protocol: "gemini",
                    reason: "functionCall.name is required",
                })?;
            output.push(json!({"type":"function_call","call_id":name,"name":name}));
        }
    }
    let terminal = super::v3_gemini_prompt_feedback_is_terminal(payload)
        || candidates.iter().any(|candidate| {
            candidate
                .get("finishReason")
                .is_some_and(|value| !value.is_null())
        });
    let status_terminality = if transport_intent == V3HubTransportIntent::Sse && !terminal {
        V3HubResponseTerminality::NonTerminal
    } else {
        V3HubResponseTerminality::Terminal
    };
    Ok(V3Resp03ProtocolGovernance {
        status_terminality,
        tool_calls: collect_v3_resp03_responses_tool_calls(&output)?,
    })
}

pub(crate) fn classify_v3_hub_relay_tool_kind(raw_kind: &str, name: &str) -> V3HubRelayToolKind {
    if name == "apply_patch" {
        return V3HubRelayToolKind::ApplyPatch;
    }
    if raw_kind == "custom_tool_call" {
        return V3HubRelayToolKind::Custom;
    }
    if name.strip_prefix("mcp.").is_some() || name.strip_prefix("mcp__").is_some() {
        return V3HubRelayToolKind::Mcp;
    }
    if name.strip_prefix("native.").is_some() || name.strip_prefix("native__").is_some() {
        return V3HubRelayToolKind::Native;
    }
    V3HubRelayToolKind::Function
}

fn resp03_payload_contains(value: &Value, predicate: &impl Fn(&str, &Value) -> bool) -> bool {
    match value {
        Value::Object(object) => object
            .iter()
            .any(|(key, value)| predicate(key, value) || resp03_payload_contains(value, predicate)),
        Value::Array(items) => items
            .iter()
            .any(|value| resp03_payload_contains(value, predicate)),
        _ => predicate("", value),
    }
}

fn resp03_has_markup(payload: &Value) -> bool {
    resp03_payload_contains(payload, &|_, value| {
        value.as_str().is_some_and(|text| text.contains('<'))
    })
}

fn harvest_v3_think_blocks_at_resp03(
    mut input: V3HubRespInbound02Normalized,
) -> V3HubRespInbound02Normalized {
    if !resp03_has_markup(input.provider_payload()) {
        return input;
    }
    let mut next = input.provider_payload().as_ref().clone();
    let changed = match input.semantic_protocol() {
        V3HubProviderWireProtocol::Responses => harvest_v3_responses_think_blocks(&mut next),
        V3HubProviderWireProtocol::OpenAiChat => harvest_v3_openai_chat_think_blocks(&mut next),
        V3HubProviderWireProtocol::Gemini => harvest_v3_gemini_think_blocks(&mut next),
        V3HubProviderWireProtocol::Anthropic => false,
    };
    if changed {
        *input.provider_payload_mut() = Arc::new(next);
    }
    input
}

/// Remove only declared standalone control labels from the semantic response
/// carriers. This increment does not harvest serialized invocations: a parsed
/// call segment is restored from its original envelope text so its payload
/// bytes, order and association remain unchanged.
fn govern_v3_relay_control_markers_at_resp03(
    input: &mut V3HubRespInbound02Normalized,
) -> Result<(), V3HubRelayResponseError> {
    if !resp03_has_markup(input.provider_payload()) {
        return Ok(());
    }
    let declarations = ToolMarkupDeclarations::default();
    let mut next = input.provider_payload().as_ref().clone();
    let changed = match input.semantic_protocol() {
        V3HubProviderWireProtocol::Responses => {
            strip_v3_responses_control_markers(&mut next, &declarations)?
        }
        V3HubProviderWireProtocol::OpenAiChat => {
            strip_v3_openai_chat_control_markers(&mut next, &declarations)?
        }
        V3HubProviderWireProtocol::Gemini | V3HubProviderWireProtocol::Anthropic => false,
    };
    if changed {
        *input.provider_payload_mut() = Arc::new(next);
    }
    Ok(())
}

fn strip_v3_relay_control_marker_text(
    text: &str,
    declarations: &ToolMarkupDeclarations,
) -> Result<Option<String>, V3HubRelayResponseError> {
    let scan = scan_tool_markup(text, declarations);
    if scan.incomplete_tool_invocation {
        return Err(V3HubRelayResponseError::UnharvestableToolMarkup);
    }
    if !scan.removed_label {
        return Ok(None);
    }
    let mut visible = String::with_capacity(text.len());
    for segment in scan.segments {
        match segment {
            ToolMarkupSegment::Text(text) => visible.push_str(text),
            // This increment keeps every serialized invocation opaque. Calls
            // in one envelope share the envelope span; restore it once.
            ToolMarkupSegment::Calls(calls) => {
                if let Some(call) = calls.first() {
                    visible.push_str(call.envelope);
                }
            }
        }
    }
    Ok(Some(visible))
}

fn strip_v3_relay_control_marker_string(
    value: &mut Value,
    declarations: &ToolMarkupDeclarations,
) -> Result<bool, V3HubRelayResponseError> {
    let Some(text) = value.as_str() else {
        return Ok(false);
    };
    let Some(stripped) = strip_v3_relay_control_marker_text(text, declarations)? else {
        return Ok(false);
    };
    *value = Value::String(stripped);
    Ok(true)
}

fn strip_v3_relay_control_marker_content(
    value: &mut Value,
    declarations: &ToolMarkupDeclarations,
) -> Result<bool, V3HubRelayResponseError> {
    match value {
        Value::String(_) => strip_v3_relay_control_marker_string(value, declarations),
        Value::Array(parts) => {
            let mut changed = false;
            for part in parts {
                match part {
                    Value::String(_) => {
                        changed |= strip_v3_relay_control_marker_string(part, declarations)?;
                    }
                    Value::Object(object) => {
                        let text_part =
                            object
                                .get("type")
                                .and_then(Value::as_str)
                                .is_none_or(|kind| {
                                    matches!(
                                        kind,
                                        "text" | "output_text" | "input_text" | "refusal"
                                    )
                                });
                        if !text_part {
                            continue;
                        }
                        if let Some(text) = object.get_mut("text") {
                            changed |= strip_v3_relay_control_marker_string(text, declarations)?;
                        }
                        if let Some(refusal) = object.get_mut("refusal") {
                            changed |= strip_v3_relay_control_marker_string(refusal, declarations)?;
                        }
                    }
                    Value::Null | Value::Bool(_) | Value::Number(_) | Value::Array(_) => {}
                }
            }
            Ok(changed)
        }
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::Object(_) => Ok(false),
    }
}

fn strip_v3_openai_chat_control_markers(
    payload: &mut Value,
    declarations: &ToolMarkupDeclarations,
) -> Result<bool, V3HubRelayResponseError> {
    let mut changed = false;
    let Some(choices) = payload.get_mut("choices").and_then(Value::as_array_mut) else {
        return Ok(false);
    };
    for choice in choices {
        // The same declared label grammar governs both materialized Chat
        // messages and projected Chat SSE delta carriers. Tool arguments,
        // reasoning and opaque fields are not text carriers here.
        for carrier in ["message", "delta"] {
            let Some(object) = choice.get_mut(carrier).and_then(Value::as_object_mut) else {
                continue;
            };
            if let Some(content) = object.get_mut("content") {
                changed |= strip_v3_relay_control_marker_content(content, declarations)?;
            }
        }
    }
    Ok(changed)
}

fn strip_v3_responses_control_markers(
    payload: &mut Value,
    declarations: &ToolMarkupDeclarations,
) -> Result<bool, V3HubRelayResponseError> {
    let mut changed = false;
    if let Some(output_text) = payload.get_mut("output_text") {
        changed |= strip_v3_relay_control_marker_string(output_text, declarations)?;
    }
    let Some(output) = payload.get_mut("output").and_then(Value::as_array_mut) else {
        return Ok(changed);
    };
    for item in output {
        match item {
            Value::String(_) => {
                changed |= strip_v3_relay_control_marker_string(item, declarations)?;
            }
            Value::Object(object) => match object.get("type").and_then(Value::as_str) {
                Some("message") => {
                    if let Some(text) = object.get_mut("text") {
                        changed |= strip_v3_relay_control_marker_string(text, declarations)?;
                    }
                    if let Some(content) = object.get_mut("content") {
                        changed |= strip_v3_relay_control_marker_content(content, declarations)?;
                    }
                }
                Some("output_text" | "refusal") => {
                    if let Some(text) = object.get_mut("text") {
                        changed |= strip_v3_relay_control_marker_string(text, declarations)?;
                    }
                    if let Some(refusal) = object.get_mut("refusal") {
                        changed |= strip_v3_relay_control_marker_string(refusal, declarations)?;
                    }
                }
                _ => {}
            },
            Value::Null | Value::Bool(_) | Value::Number(_) | Value::Array(_) => {}
        }
    }
    Ok(changed)
}

#[derive(Default)]
pub(crate) struct V3ThinkHarvest {
    visible_text: String,
    reasoning_segments: Vec<String>,
    changed: bool,
}

/// Whole-attempt owner of the `think` block rule. The committed Relay client
/// projection applies the same rule while the text arrives, so this function and
/// `relay_client_frames` are bound by a parity gate.
pub(crate) fn harvest_v3_think_text(text: &str) -> V3ThinkHarvest {
    let mut output = String::new();
    let mut reasoning_segments = Vec::new();
    let mut cursor = 0usize;
    let mut changed = false;
    while let Some(relative_start) = text[cursor..].find("<think>") {
        let start = cursor + relative_start;
        output.push_str(&text[cursor..start].replace("</think>", ""));
        let content_start = start + "<think>".len();
        let Some(relative_end) = text[content_start..].find("</think>") else {
            output.push_str(&text[content_start..]);
            changed = true;
            return V3ThinkHarvest {
                visible_text: output,
                reasoning_segments,
                changed,
            };
        };
        let end = content_start + relative_end;
        if let Some(reasoning) = read_v3_resp03_trimmed_owned(&text[content_start..end]) {
            reasoning_segments.push(reasoning);
        }
        cursor = end + "</think>".len();
        changed = true;
    }
    let trailing = &text[cursor..];
    if trailing.contains("</think>") {
        output.push_str(&trailing.replace("</think>", ""));
        changed = true;
    } else {
        output.push_str(trailing);
    }
    V3ThinkHarvest {
        visible_text: output,
        reasoning_segments,
        changed,
    }
}

fn read_v3_resp03_trimmed_owned(text: &str) -> Option<String> {
    let trimmed = text.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

fn v3_resp03_reasoning_item(reasoning_segments: Vec<String>) -> Value {
    let mut summary = Vec::new();
    for text in reasoning_segments {
        let Some(text) = read_v3_resp03_trimmed_owned(&text) else {
            continue;
        };
        summary.push(json!({"type":"summary_text","text":text}));
    }
    json!({
        "type": "reasoning",
        "summary": summary
    })
}

/// Each final output lists the pre-transformation positions it derives from.
/// Update the sole candidate business extension at the transformation owner;
/// no identity markers or copied responses travel through the payload.
pub(crate) fn remap_v3_response_candidate_output_indices(
    payload: &mut Value,
    output_sources: &[Vec<usize>],
) {
    let Some(outcomes) = payload
        .get_mut("gemini_candidate_outcomes")
        .and_then(Value::as_array_mut)
    else {
        return;
    };
    for outcome in outcomes {
        let Some(indices) = outcome
            .get_mut("output_indices")
            .and_then(Value::as_array_mut)
        else {
            continue;
        };
        let final_indices = output_sources
            .iter()
            .enumerate()
            .filter(|(_, sources)| {
                sources.iter().any(|source| {
                    indices
                        .iter()
                        .any(|index| index.as_u64() == Some(*source as u64))
                })
            })
            .map(|(index, _)| json!(index))
            .collect();
        *indices = final_indices;
    }
}

fn harvest_v3_responses_think_blocks(payload: &mut Value) -> bool {
    let Some(object) = payload.as_object_mut() else {
        return false;
    };
    let Some(output) = object.get_mut("output").and_then(Value::as_array_mut) else {
        return false;
    };
    let mut changed = false;
    let mut next_output = Vec::with_capacity(output.len());
    let mut output_sources = Vec::with_capacity(output.len());
    let mut aggregate_output_text = String::new();
    for (source, mut item) in std::mem::take(output).into_iter().enumerate() {
        let mut reasoning_segments = Vec::new();
        if harvest_v3_responses_output_item_think_blocks(&mut item, &mut reasoning_segments) {
            changed = true;
            if !reasoning_segments.is_empty() {
                next_output.push(v3_resp03_reasoning_item(reasoning_segments));
                output_sources.push(vec![source]);
            }
        }
        if !is_v3_resp03_empty_visible_text_item(&item) {
            append_v3_resp03_output_text_segments(&mut aggregate_output_text, &item);
            next_output.push(item);
            output_sources.push(vec![source]);
        } else {
            changed = true;
        }
    }
    *output = next_output;
    if changed {
        if aggregate_output_text.trim().is_empty() {
            object.remove("output_text");
        } else {
            object.insert(
                "output_text".to_string(),
                Value::String(aggregate_output_text),
            );
        }
        remap_v3_response_candidate_output_indices(payload, &output_sources);
    }
    changed
}

fn harvest_v3_responses_output_item_think_blocks(
    item: &mut Value,
    reasoning_segments: &mut Vec<String>,
) -> bool {
    let Some(row) = item.as_object_mut() else {
        return false;
    };
    let item_type = row.get("type").and_then(Value::as_str).unwrap_or_default();
    let mut changed = false;
    match item_type {
        "output_text" => {
            if let Some(text) = row.get("text").and_then(Value::as_str) {
                let harvest = harvest_v3_think_text(text);
                if harvest.changed {
                    changed = true;
                    reasoning_segments.extend(harvest.reasoning_segments);
                    row.insert("text".to_string(), Value::String(harvest.visible_text));
                }
            }
        }
        "message" => {
            if let Some(content) = row.get_mut("content").and_then(Value::as_array_mut) {
                for part in content {
                    let Some(part_row) = part.as_object_mut() else {
                        continue;
                    };
                    if !matches!(
                        part_row.get("type").and_then(Value::as_str),
                        Some("output_text" | "text")
                    ) {
                        continue;
                    }
                    let Some(text) = part_row.get("text").and_then(Value::as_str) else {
                        continue;
                    };
                    let harvest = harvest_v3_think_text(text);
                    if harvest.changed {
                        changed = true;
                        reasoning_segments.extend(harvest.reasoning_segments);
                        part_row.insert("text".to_string(), Value::String(harvest.visible_text));
                    }
                }
            }
        }
        _ => {}
    }
    changed
}

fn is_v3_resp03_empty_visible_text_item(item: &Value) -> bool {
    let Some(row) = item.as_object() else {
        return false;
    };
    match row.get("type").and_then(Value::as_str) {
        Some("output_text") => row
            .get("text")
            .and_then(Value::as_str)
            .is_some_and(|text| text.trim().is_empty()),
        Some("message") => row
            .get("content")
            .and_then(Value::as_array)
            .is_some_and(|parts| {
                parts.iter().all(|part| {
                    let Some(part_row) = part.as_object() else {
                        return false;
                    };
                    if !matches!(
                        part_row.get("type").and_then(Value::as_str),
                        Some("output_text" | "text")
                    ) {
                        return false;
                    }
                    part_row
                        .get("text")
                        .and_then(Value::as_str)
                        .is_some_and(|text| text.trim().is_empty())
                })
            }),
        _ => false,
    }
}

fn append_v3_resp03_output_text_segments(output_text: &mut String, item: &Value) {
    let Some(row) = item.as_object() else {
        return;
    };
    match row.get("type").and_then(Value::as_str) {
        Some("output_text") => {
            if let Some(text) = row.get("text").and_then(Value::as_str) {
                output_text.push_str(text);
            }
        }
        Some("message") => {
            if let Some(parts) = row.get("content").and_then(Value::as_array) {
                for part in parts {
                    if let Some(text) = part
                        .as_object()
                        .filter(|part_row| {
                            matches!(
                                part_row.get("type").and_then(Value::as_str),
                                Some("output_text" | "text")
                            )
                        })
                        .and_then(|part_row| part_row.get("text"))
                        .and_then(Value::as_str)
                    {
                        output_text.push_str(text);
                    }
                }
            }
        }
        _ => {}
    }
}

fn harvest_v3_openai_chat_think_blocks(payload: &mut Value) -> bool {
    let Some(choices) = payload.get_mut("choices").and_then(Value::as_array_mut) else {
        return false;
    };
    let mut changed = false;
    for choice in choices {
        let Some(message) = choice.get_mut("message").and_then(Value::as_object_mut) else {
            continue;
        };
        let Some(content) = message.get("content").and_then(Value::as_str) else {
            continue;
        };
        let harvest = harvest_v3_think_text(content);
        if !harvest.changed {
            continue;
        }
        changed = true;
        message.insert("content".to_string(), Value::String(harvest.visible_text));
        append_v3_resp03_openai_chat_reasoning_content(message, harvest.reasoning_segments);
    }
    changed
}

fn append_v3_resp03_openai_chat_reasoning_content(
    message: &mut Map<String, Value>,
    reasoning_segments: Vec<String>,
) {
    let mut joined = message
        .get("reasoning_content")
        .and_then(Value::as_str)
        .map(|name| name.trim())
        .filter(|text| !text.is_empty())
        .map(str::to_string)
        .unwrap_or_default();
    for segment in reasoning_segments {
        let Some(segment) = read_v3_resp03_trimmed_owned(&segment) else {
            continue;
        };
        if !joined.is_empty() {
            joined.push('\n');
        }
        joined.push_str(&segment);
    }
    if !joined.is_empty() {
        message.insert("reasoning_content".to_string(), Value::String(joined));
    }
}

/// Strip the registered ToolThinking auxiliary fields (`reason` and
/// `goal_alignment_confidence`) from a complete provider response before it is
/// projected to the client. Native tool arguments, ordinary reasoning and all
/// other business content pass through unchanged.
pub(crate) fn strip_v3_tool_thinking_fields_at_resp03(payload: &mut Value, enabled: bool) {
    scrub_v3_provider_model_identity_instructions(payload);
    if !enabled {
        return;
    }
    strip_v3_tool_thinking_request_artifacts_at_resp03(payload);
    strip_v3_openai_chat_tool_thinking_delta_at_resp03(payload);
    strip_v3_tool_thinking_fields_from_json_at_resp03(payload);
}

/// Resp03 removes the request-local tool-list projection when a provider
/// echoes the final provider-bound `tools` list in its response.  This is
/// deliberately limited to the exact guidance text and the three injected
/// schema properties; it never traverses native tool-call argument objects.
pub(crate) fn strip_v3_tool_thinking_request_artifacts_at_resp03(payload: &mut Value) {
    fn visit(value: &mut Value) {
        match value {
            Value::Object(object) => {
                if let Some(tools) = object.get_mut("tools").and_then(Value::as_array_mut) {
                    for tool in tools {
                        strip_tool(tool);
                    }
                }
                for child in object.values_mut() {
                    visit(child);
                }
            }
            Value::Array(values) => {
                for value in values {
                    visit(value);
                }
            }
            Value::String(_) | Value::Null | Value::Bool(_) | Value::Number(_) => {}
        }
    }

    fn strip_tool(tool: &mut Value) {
        let Some(object) = tool.as_object_mut() else {
            return;
        };
        strip_guidance(object.get_mut("description"));
        if let Some(function) = object.get_mut("function").and_then(Value::as_object_mut) {
            strip_guidance(function.get_mut("description"));
            strip_schema(function.get_mut("parameters"));
        }
        strip_schema(object.get_mut("parameters"));
        strip_schema(object.get_mut("input_schema"));
    }

    fn strip_guidance(value: Option<&mut Value>) {
        let Some(Value::String(text)) = value else {
            return;
        };
        let marker = "工具调用协议（只适用于本轮工具调用";
        let Some(start) = text.find(marker) else {
            return;
        };
        text.truncate(start);
        while text.ends_with([' ', '\n', '\r']) {
            text.pop();
        }
    }

    fn strip_schema(value: Option<&mut Value>) {
        let Some(schema) = value.and_then(Value::as_object_mut) else {
            return;
        };
        let Some(properties) = schema.get_mut("properties").and_then(Value::as_object_mut) else {
            return;
        };
        // Provider response echoes may preserve the request-local auxiliary
        // field names while dropping their descriptions.  Req04 rejects
        // native collisions before injection, so field names are the stable
        // request-local identity at Resp03; description matching is not.
        let injected = ["reason", "goal_alignment_confidence", "model_id"];
        let mut removed = Vec::new();
        for name in injected {
            if properties.contains_key(name) {
                properties.remove(name);
                removed.push(name);
            }
        }
        if let Some(required) = schema.get_mut("required").and_then(Value::as_array_mut) {
            required.retain(|field| {
                !removed
                    .iter()
                    .any(|removed| field.as_str() == Some(*removed))
            });
        }
    }

    visit(payload);
}

fn strip_v3_openai_chat_tool_thinking_delta_at_resp03(payload: &mut Value) {
    let Some(choices) = payload.get_mut("choices").and_then(Value::as_array_mut) else {
        return;
    };
    for choice in choices {
        let Some(delta) = choice.get_mut("delta").and_then(Value::as_object_mut) else {
            continue;
        };
        let Some(tool_calls) = delta.get_mut("tool_calls").and_then(Value::as_array_mut) else {
            continue;
        };
        for tool_call in tool_calls.iter_mut() {
            let Some(function) = tool_call.get_mut("function").and_then(Value::as_object_mut)
            else {
                continue;
            };
            let Some(arguments) = function.get("arguments").and_then(Value::as_str) else {
                continue;
            };
            let Some(mut parameter) = parse_v3_resp03_unambiguous_object(arguments) else {
                continue;
            };
            if v3_tool_thinking_fields_from_parameter_value_at_resp03(&parameter).is_none() {
                continue;
            }
            strip_v3_tool_thinking_fields_from_parameter_value_at_resp03(&mut parameter);
            let Ok(redacted_arguments) = serde_json::to_string(&parameter) else {
                continue;
            };
            function.insert("arguments".to_string(), Value::String(redacted_arguments));
        }
    }
}

/// Redact tool-thinking fields on a native Anthropic SSE stream.
/// Anthropic emits tool use as `content_block_*`, so it cannot be routed
/// through the Responses `response.*` event classifier. The same Resp03
/// argument buffer is used so direct and relay closeout stay consistent.
pub(crate) fn map_v3_anthropic_tool_thinking_stream_event_at_resp03(
    payload: &mut Value,
    argument_buffers: &mut Vec<String>,
) {
    let event_type = payload
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let Some(index) = payload
        .get("index")
        .and_then(Value::as_u64)
        .and_then(|value| usize::try_from(value).ok())
    else {
        return;
    };
    match event_type {
        "content_block_start" => {
            let Some(block) = payload
                .get_mut("content_block")
                .and_then(Value::as_object_mut)
            else {
                return;
            };
            if block.get("type").and_then(Value::as_str) != Some("tool_use") {
                return;
            }
            if let Some(input) = block.get_mut("input") {
                if !input.is_object() {
                    return;
                }
                if v3_tool_thinking_fields_from_parameter_value_at_resp03(input).is_some() {
                    strip_v3_tool_thinking_fields_from_parameter_value_at_resp03(input);
                }
            }
        }
        "content_block_delta" => {
            let Some(delta) = payload.get_mut("delta").and_then(Value::as_object_mut) else {
                return;
            };
            if delta.get("type").and_then(Value::as_str) != Some("input_json_delta") {
                return;
            }
            let Some(partial_json) = delta
                .get("partial_json")
                .and_then(Value::as_str)
                .map(str::to_string)
            else {
                return;
            };
            if argument_buffers.len() <= index {
                argument_buffers.resize(index + 1, String::new());
            }
            let buffer = &mut argument_buffers[index];
            buffer.push_str(&partial_json);
            // Do not forward an incomplete fragment: the auxiliary fields may
            // be present before the native JSON object closes. Once complete,
            // emit the redacted native parameter object as one equivalent
            // fragment, preserving every non-auxiliary argument.
            delta.insert("partial_json".to_string(), Value::String(String::new()));
            if let Ok(mut object) = serde_json::from_str::<Value>(buffer) {
                if object.as_object().is_some() {
                    strip_v3_tool_thinking_fields_from_parameter_value_at_resp03(&mut object);
                    if let Ok(redacted) = serde_json::to_string(&object) {
                        delta.insert("partial_json".to_string(), Value::String(redacted));
                    }
                }
            }
        }
        _ => {}
    }
}

/// Map a complete Responses SSE semantic event after the stream collector has
/// already observed the corresponding function-call name.  Responses emits
/// the assistant text and the function-call item as separate events, so the
/// normal whole-payload mapper cannot associate them one frame at a time.
/// Stream-level ToolThinking redaction for Responses SSE events.  Arguments
/// are buffered only while a complete JSON object is being assembled; the
/// auxiliary fields are removed once the object is complete and the native
/// arguments are projected verbatim. No observation or synthetic visible
/// reasoning is produced at this stage.
pub(crate) fn map_v3_tool_thinking_stream_event_at_resp03(
    payload: &mut Value,
    enabled: bool,
    argument_buffers: Option<&mut Vec<String>>,
) {
    if !enabled {
        return;
    }
    if payload.get("object").and_then(Value::as_str) == Some("chat.completion.chunk") {
        // OpenAI Chat streams native arguments in fragments. The buffered
        // handler withholds a fragment until the whole parameter object is
        // complete, then emits it with the registered auxiliary fields removed.
        if let Some(buffers) = argument_buffers {
            strip_v3_openai_chat_tool_thinking_chunk_at_resp03(payload, buffers);
        } else {
            strip_v3_openai_chat_tool_thinking_delta_at_resp03(payload);
        }
        return;
    }
    let event_type = payload
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if event_type == "response.created" {
        // The provider may echo the request-local tool-list projection in the
        // opening frame. Resp03 owns its removal here so the injected guidance
        // text and auxiliary schema fields never reach the client.
        strip_v3_tool_thinking_request_artifacts_at_resp03(payload);
        return;
    }
    if event_type == "response.function_call_arguments.delta" {
        let Some(delta) = payload.get("delta").and_then(Value::as_str) else {
            return;
        };
        let output_index = payload
            .get("output_index")
            .and_then(Value::as_u64)
            .and_then(|index| usize::try_from(index).ok())
            .unwrap_or(0);
        if let Some(buffers) = argument_buffers {
            if buffers.len() <= output_index {
                buffers.resize(output_index + 1, String::new());
            }
            buffers[output_index].push_str(delta);
            // A provider argument fragment is not yet the complete parameter
            // object: do not expose the auxiliary fields one delta at a time.
            // The complete redacted object is emitted at the `done` event.
            payload["delta"] = Value::String(String::new());
        }
        return;
    }
    if event_type == "response.function_call_arguments.done" {
        let output_index = payload
            .get("output_index")
            .and_then(Value::as_u64)
            .and_then(|index| usize::try_from(index).ok())
            .unwrap_or(0);
        let buffered_arguments = argument_buffers.as_deref().and_then(|buffers| {
            buffers
                .get(output_index)
                .filter(|arguments| !arguments.is_empty())
                .map(String::as_str)
        });
        let Some(arguments) =
            buffered_arguments.or_else(|| payload.get("arguments").and_then(Value::as_str))
        else {
            return;
        };
        let arguments_were_buffered = buffered_arguments.is_some();
        let Some(mut parameter) = parse_v3_resp03_unambiguous_object(arguments) else {
            if arguments_were_buffered {
                payload["arguments"] = Value::String(arguments.to_string());
            }
            return;
        };
        if v3_tool_thinking_fields_from_parameter_value_at_resp03(&parameter).is_none() {
            if arguments_were_buffered {
                payload["arguments"] = Value::String(arguments.to_string());
            }
            return;
        }
        strip_v3_tool_thinking_fields_from_parameter_value_at_resp03(&mut parameter);
        let Ok(redacted_arguments) = serde_json::to_string(&parameter) else {
            return;
        };
        payload["arguments"] = Value::String(redacted_arguments);
        return;
    }
    if event_type == "response.output_item.done" {
        let is_message = payload.pointer("/item/type").and_then(Value::as_str) == Some("message");
        if !is_message {
            if let Some(item) = payload.get_mut("item").and_then(Value::as_object_mut) {
                strip_v3_tool_thinking_fields_from_object_at_resp03(item);
            }
        }
    }
}

fn strip_v3_openai_chat_tool_thinking_chunk_at_resp03(
    payload: &mut Value,
    argument_buffers: &mut Vec<String>,
) {
    let Some(choices) = payload.get_mut("choices").and_then(Value::as_array_mut) else {
        return;
    };
    for choice in choices {
        let Some(delta) = choice.get_mut("delta").and_then(Value::as_object_mut) else {
            continue;
        };
        let Some(tool_calls) = delta.get_mut("tool_calls").and_then(Value::as_array_mut) else {
            continue;
        };
        for tool_call in tool_calls {
            let buffer_index = tool_call
                .get("index")
                .and_then(Value::as_u64)
                .and_then(|index| usize::try_from(index).ok())
                .unwrap_or(0);
            let Some(function) = tool_call.get_mut("function").and_then(Value::as_object_mut)
            else {
                continue;
            };
            let Some(arguments) = function
                .get("arguments")
                .and_then(Value::as_str)
                .map(str::to_owned)
            else {
                continue;
            };
            if argument_buffers.len() <= buffer_index {
                argument_buffers.resize(buffer_index + 1, String::new());
            }
            let buffer = &mut argument_buffers[buffer_index];
            buffer.push_str(&arguments);
            let Some(mut parameter) = parse_v3_resp03_unambiguous_object(buffer) else {
                // The fragment is intentionally withheld until the complete
                // parameter object is available; otherwise the auxiliary fields
                // would leak one delta at a time to the client.
                function.insert("arguments".to_string(), Value::String(String::new()));
                continue;
            };
            strip_v3_tool_thinking_fields_from_parameter_value_at_resp03(&mut parameter);
            let Ok(redacted_arguments) = serde_json::to_string(&parameter) else {
                continue;
            };
            function.insert("arguments".to_string(), Value::String(redacted_arguments));
        }
    }
}

fn v3_is_tool_call_object_at_resp03(object: &serde_json::Map<String, Value>) -> bool {
    let object_type = object.get("type").and_then(Value::as_str);
    if matches!(
        object_type,
        Some("tool_use" | "tool_call" | "function_call" | "custom_tool_call")
    ) {
        return true;
    }
    if object_type == Some("function") {
        return object.contains_key("arguments")
            || object.contains_key("call_id")
            || object.contains_key("id")
            || object
                .get("function")
                .and_then(Value::as_object)
                .is_some_and(|function| {
                    function.contains_key("arguments")
                        || function.contains_key("input")
                        || function.contains_key("args")
                });
    }
    if object
        .get("functionCall")
        .and_then(Value::as_object)
        .and_then(|function_call| function_call.get("name"))
        .and_then(Value::as_str)
        .is_some()
    {
        return true;
    }
    if object.get("name").and_then(Value::as_str).is_some()
        && (object.contains_key("args")
            || object.contains_key("arguments")
            || object.contains_key("input"))
    {
        return true;
    }
    object
        .get("function")
        .and_then(Value::as_object)
        .and_then(|function| function.get("name"))
        .and_then(Value::as_str)
        .is_some()
        && (object.contains_key("arguments")
            || object.contains_key("call_id")
            || object.contains_key("id")
            || object
                .get("function")
                .and_then(Value::as_object)
                .is_some_and(|function| {
                    function.contains_key("arguments")
                        || function.contains_key("input")
                        || function.contains_key("args")
                }))
}

fn harvest_v3_gemini_think_blocks(payload: &mut Value) -> bool {
    let Some(candidates) = payload.get_mut("candidates").and_then(Value::as_array_mut) else {
        return false;
    };
    let mut changed = false;
    for candidate in candidates {
        let Some(parts) = candidate
            .get_mut("content")
            .and_then(|content| content.get_mut("parts"))
            .and_then(Value::as_array_mut)
        else {
            continue;
        };
        for part in parts {
            let Some(row) = part.as_object_mut() else {
                continue;
            };
            let Some(text) = row.get("text").and_then(Value::as_str) else {
                continue;
            };
            let harvest = harvest_v3_think_text(text);
            if !harvest.changed {
                continue;
            }
            changed = true;
            row.insert("text".to_string(), Value::String(harvest.visible_text));
            let mut thought = String::new();
            for segment in harvest.reasoning_segments {
                let Some(segment) = read_v3_resp03_trimmed_owned(&segment) else {
                    continue;
                };
                if !thought.is_empty() {
                    thought.push('\n');
                }
                thought.push_str(&segment);
            }
            if !thought.is_empty() {
                row.insert("thought".to_string(), Value::String(thought));
            }
        }
    }
    changed
}

fn project_v3_apply_patch_freeform_calls_at_resp03(
    mut input: V3HubRespInbound02Normalized,
) -> V3HubRespInbound02Normalized {
    if !input
        .provider_payload()
        .get("output")
        .and_then(Value::as_array)
        .is_some_and(|items| items.iter().any(|item| item["name"] == "apply_patch"))
    {
        return input;
    }
    let mut next = input.provider_payload().as_ref().clone();
    let mut changed = false;
    if let Some(output) = next
        .as_object_mut()
        .and_then(|object| object.get_mut("output"))
        .and_then(Value::as_array_mut)
    {
        for item in output {
            let Some(row) = item.as_object_mut() else {
                continue;
            };
            changed |= project_v3_apply_patch_freeform_output_item_at_resp03(row);
        }
    }
    if changed {
        *input.provider_payload_mut() = Arc::new(next);
    }
    input
}

fn project_v3_apply_patch_freeform_output_item_at_resp03(row: &mut Map<String, Value>) -> bool {
    let item_type = row
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    if !matches!(
        item_type.as_str(),
        "function_call" | "custom_tool_call" | "tool_call"
    ) {
        return false;
    }
    if read_v3_apply_patch_tool_name(row).as_deref() != Some("apply_patch") {
        return false;
    }
    if item_type == "custom_tool_call" {
        // The input of a native custom tool call is already freeform client
        // input. A JSON-looking patch is still native input, not a wrapper.
        // Tool-thinking extraction owns explicit wrappers; this projection
        // owns only legacy function calls.
        return false;
    }

    let input = row
        .get("arguments")
        .or_else(|| row.get("input"))
        .or_else(|| row.get("args"))
        .map(normalize_v3_apply_patch_freeform_value_for_client)
        .unwrap_or_default();
    if let Some(call_id) = row
        .get("call_id")
        .or_else(|| row.get("id"))
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
    {
        row.insert("call_id".to_string(), Value::String(call_id));
    }
    row.insert(
        "type".to_string(),
        Value::String("custom_tool_call".to_string()),
    );
    row.insert("name".to_string(), Value::String("apply_patch".to_string()));
    row.insert("input".to_string(), Value::String(input));
    row.remove("arguments");
    row.remove("args");
    row.remove("function");
    true
}

fn read_v3_apply_patch_tool_name(row: &Map<String, Value>) -> Option<String> {
    row.get("name")
        .and_then(Value::as_str)
        .or_else(|| {
            row.get("function")
                .and_then(Value::as_object)
                .and_then(|function| function.get("name"))
                .and_then(Value::as_str)
        })
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(|value| value.to_ascii_lowercase())
}

fn normalize_v3_apply_patch_freeform_value_for_client(value: &Value) -> String {
    match value {
        Value::String(raw) => normalize_v3_apply_patch_freeform_input_for_client(raw),
        Value::Object(record) => record
            .get("patch")
            .or_else(|| record.get("input"))
            .and_then(Value::as_str)
            .map(ToString::to_string)
            .unwrap_or_else(|| value.to_string()),
        _ => value.to_string(),
    }
}

fn normalize_v3_apply_patch_freeform_input_for_client(arguments_text: &str) -> String {
    let parsed = arguments_text.parse::<Value>().ok();
    let Some(Value::Object(record)) = parsed else {
        return arguments_text.to_string();
    };
    record
        .get("patch")
        .or_else(|| record.get("input"))
        .and_then(Value::as_str)
        .map(ToString::to_string)
        .unwrap_or_else(|| arguments_text.to_string())
}

#[cfg(test)]
#[path = "operators/chat_process_resp/resp_chat_process_03_governed_tests.rs"]
mod resp_chat_process_03_governed_tests;

#[cfg(test)]
#[path = "operators/chat_process_resp/resp_chat_process_03_governed_inline_tests.rs"]
mod tests;

#[cfg(test)]
mod canonical_govern_registry_tests {
    use super::*;

    #[test]
    fn p5_ws2_encoded_custom_wrapper_unwraps_complete_json() {
        let encoded =
            serde_json::to_string(r#"{"input":"native input","reason":"call the tool"}"#).unwrap();
        let mut call = json!({"type":"custom_tool_call","name":"apply_patch","input":encoded});
        assert_eq!(
            v3_custom_tool_thinking_wrapper_at_resp03(call.as_object().unwrap())
                .unwrap()
                .1,
            "native input"
        );
        strip_v3_tool_thinking_fields_from_json_at_resp03(&mut call);
        assert_eq!(call["input"], "native input");
    }

    #[test]
    fn p5_ws2_encoded_custom_wrapper_trailing_data_preserves_raw_input() {
        let encoded =
            serde_json::to_string(r#"{"input":"native input","reason":"call the tool"}"#).unwrap();
        for suffix in [" trailing", " {}", " null", "\"second string\""] {
            let raw = format!("  {encoded}{suffix}\n");
            let mut call = json!({"type":"custom_tool_call","name":"apply_patch","input":raw});
            assert!(v3_custom_tool_thinking_wrapper_at_resp03(call.as_object().unwrap()).is_none());
            strip_v3_tool_thinking_fields_from_json_at_resp03(&mut call);
            assert_eq!(call["input"], raw);
        }
    }

    #[test]
    fn p5_ws2_resp03_disabled_policy_preserves_payload_arc_and_argument_text() {
        for arguments in [
            r#"{"x":1,"x":2}"#,
            "not json",
            r#"{"input":"native","reason":"opaque"}"#,
        ] {
            let input = resp02(json!({"id":"p5", "status":"completed", "output":[
                {"type":"function_call", "call_id":"call_p5", "name":"tool", "arguments":arguments}]}));
            let original = Arc::clone(input.provider_payload());
            let outcome = compile_v3_hub_relay_response_hooks()
                .govern(
                    input,
                    &V3HubRelayResponseHookProfile::empty().with_complete_provider_attempt(true),
                )
                .unwrap();
            assert!(Arc::ptr_eq(
                &original,
                outcome.data.previous.provider_payload()
            ));
            assert_eq!(
                outcome.finalized_payload()["output"][0]["arguments"],
                arguments
            );
        }
    }

    #[test]
    fn p5_ws2_resp03_ambiguous_wrapper_is_not_lossily_rewritten() {
        assert!(parse_v3_custom_tool_wrapper_for_resp03(
            r#"{"input":"one","input":"two","reason":"why"}"#
        )
        .is_none());
        let (input, _) =
            parse_v3_custom_tool_wrapper_for_resp03(r#"{"input":"one","reason":"why"}"#).unwrap();
        assert_eq!(input, "one");
    }

    fn resp02(payload: Value) -> V3HubRespInbound02Normalized {
        let resp01 = build_v3_provider_resp_inbound_01_raw(
            payload,
            V3HubEntryProtocol::Responses,
            V3HubProviderWireProtocol::Responses,
            V3HubExecutionMode::Relay,
            V3HubInvocationSource::Client,
            V3HubTransportIntent::Json,
        );
        let compat = build_provider_resp_compat_02_from_v3_provider_resp_inbound_01(resp01)
            .expect("Resp01 must normalize");
        build_v3_hub_resp_inbound_02_from_provider_resp_compat_02(compat)
            .expect("Resp02 must build")
    }

    fn success_payload() -> Value {
        json!({
            "id": "resp_registry_sidecar",
            "model": "client-visible-model",
            "status": "completed",
            "output": [
                {
                    "type": "message",
                    "content": [{
                        "type": "output_text",
                        "text": "<think>typed sidecar</think>visible"
                    }]
                },
                {
                    "type": "function_call",
                    "call_id": "call_registry_web_search",
                    "name": "web_search",
                    "arguments": "{\"query\":\"registry\"}"
                },
                {
                    "type": "function_call",
                    "call_id": "call_registry_followup",
                    "name": "registry_followup",
                    "arguments": "{\"item\":\"preserved\"}"
                }
            ]
        })
    }

    fn success_profile() -> V3HubRelayResponseHookProfile {
        V3HubRelayResponseHookProfile::empty()
    }

    #[test]
    fn canonical_registry_govern_returns_transformation_and_typed_side_outputs() {
        let profile = success_profile();
        let expected = govern_v3_hub_relay_response(resp02(success_payload()), &profile)
            .expect("direct governance must succeed")
            .finalized_payload()
            .clone();
        assert_eq!(
            expected["output"][0]["summary"][0]["text"],
            json!("typed sidecar")
        );
        assert!(!expected.to_string().contains("<think>"));
        assert!(expected.to_string().contains("call_registry_web_search"));
        assert!(expected.to_string().contains("call_registry_followup"));
        assert!(expected.to_string().contains("preserved"));

        let outcome = compile_v3_hub_relay_response_hooks()
            .govern(resp02(success_payload()), &profile)
            .expect("public registry governance must succeed");

        assert_eq!(outcome.finalized_payload(), &expected);
        assert_eq!(outcome.terminality(), V3HubResponseTerminality::NonTerminal);
    }

    #[test]
    fn canonical_registry_govern_preserves_the_original_typed_error() {
        let expected = V3HubRelayResponseError::UnsupportedStatus {
            status: "typed-registry-error".to_string(),
        };
        let error = compile_v3_hub_relay_response_hooks()
            .govern(
                resp02(json!({
                    "id": "resp_registry_error",
                    "status": "typed-registry-error",
                    "output": []
                })),
                &V3HubRelayResponseHookProfile::empty(),
            )
            .expect_err("typed governance failure must remain an error");

        assert_eq!(error, expected);
    }

    fn assert_sdk_payload(
        input: V3HubRespInbound02Normalized,
        _: &V3HubRelayResponseHookProfile,
    ) -> Result<V3HubRespChatProcess03Outcome, V3HubRelayResponseError> {
        assert_eq!(input.provider_payload().as_ref()["id"], "sdk-input-truth");
        Err(V3HubRelayResponseError::UnsupportedStatus {
            status: "sdk-input-observed".to_string(),
        })
    }

    #[test]
    fn canonical_govern_operator_consumes_sdk_input_not_captured_payload() {
        let side_output = Arc::new(Mutex::new(None));
        let operator = GovernChatResponseOperator::new(
            resp02(json!({
                "id": "captured-payload-must-not-run",
                "status": "completed",
                "output": []
            })),
            &V3HubRelayResponseHookProfile::empty(),
            assert_sdk_payload,
            side_output.clone(),
        );
        let context = OperatorContext {
            identity: pipeline_runtime::Identity {
                project_id: "routecodex-v3".to_string(),
                graph_id: "registry-test".to_string(),
                graph_version: "1".to_string(),
                execution_id: "sdk-input-test".to_string(),
                attempt_id: "client-entry".to_string(),
            },
            node_id: "govern_chat_response".to_string(),
        };

        let error = operator
            .execute(
                json!({
                    "id": "sdk-input-truth",
                    "status": "completed",
                    "output": []
                }),
                &context,
            )
            .expect_err("typed governance failure must not return empty business success");

        assert_eq!(
            error,
            "unsupported provider response status: sdk-input-observed"
        );
        let captured = side_output.lock().expect("side-output must lock");
        match captured.as_ref() {
            Some(GovernedResponseSideOutput::Error(
                V3HubRelayResponseError::UnsupportedStatus { status },
            )) => assert_eq!(status, "sdk-input-observed"),
            other => panic!("expected typed governance error sidecar, found {other:?}"),
        }
    }

    fn typed_success_from_sdk_input(
        mut input: V3HubRespInbound02Normalized,
        _: &V3HubRelayResponseHookProfile,
    ) -> Result<V3HubRespChatProcess03Outcome, V3HubRelayResponseError> {
        assert_eq!(input.provider_payload().as_ref()["id"], "sdk-input-truth");
        let mut payload = input.provider_payload().as_ref().clone();
        payload["transformed_by"] = json!("sdk-output");
        *input.provider_payload_mut() = Arc::new(payload);
        Ok(V3HubRespChatProcess03Outcome {
            data: V3HubRespChatProcess03Governed {
                previous: input,
                terminality: V3HubResponseTerminality::Terminal,
                tool_calls: Vec::new(),
            },
        })
    }

    #[test]
    fn canonical_govern_operator_uses_sdk_output_as_business_payload() {
        let side_output = Arc::new(Mutex::new(None));
        let operator = GovernChatResponseOperator::new(
            resp02(json!({
                "id": "captured-payload-must-not-run",
                "status": "completed",
                "output": []
            })),
            &V3HubRelayResponseHookProfile::empty(),
            typed_success_from_sdk_input,
            side_output.clone(),
        );
        let context = OperatorContext {
            identity: pipeline_runtime::Identity {
                project_id: "routecodex-v3".to_string(),
                graph_id: "registry-test".to_string(),
                graph_version: "1".to_string(),
                execution_id: "sdk-output-test".to_string(),
                attempt_id: "client-entry".to_string(),
            },
            node_id: "govern_chat_response".to_string(),
        };

        let output = operator
            .execute(
                json!({
                    "id": "sdk-input-truth",
                    "status": "completed",
                    "output": []
                }),
                &context,
            )
            .expect("successful typed governance must complete the SDK node");

        assert_eq!(output["id"], "sdk-input-truth");
        assert_eq!(output["transformed_by"], "sdk-output");
        assert!(!output
            .as_object()
            .expect("output must be an object")
            .is_empty());
        let captured = side_output.lock().expect("side-output must lock");
        assert!(matches!(
            captured.as_ref(),
            Some(GovernedResponseSideOutput::Complete(outcome))
                if outcome.finalized_payload()["transformed_by"] == "sdk-output"
        ));
    }

    #[test]
    fn govern_execution_preserves_runner_error_when_no_typed_error_was_captured() {
        let runner_error = OperationRunnerError {
            message: "runner failed before operator execution".to_string(),
        };
        let error = resolve_governed_response_execution(Err(runner_error), None)
            .expect_err("runner failure must remain an error");

        assert_eq!(
            error,
            V3HubRelayResponseError::ProviderCompatFailed {
                reason:
                    "canonical response governance failed: runner failed before operator execution"
                        .to_string(),
            }
        );
    }
}
