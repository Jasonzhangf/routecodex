//! Resp03 治理骨架：`V3HubRespChatProcess03Governed` / Outcome 型面、密文清理、
//! source-explicit summary 事实，与各 wire 协议的 finish reason 治理。

use serde_json::{json, Value};
use std::ops::Deref;

use super::*;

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
pub(crate) fn strip_v3_resp03_encrypted_reasoning_content(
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
    pub(crate) data: V3HubRespChatProcess03Governed,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum V3Resp03FinishReasonBranch {
    ToolCall,
    Stop,
    Other,
}

pub(crate) struct V3Resp03ProtocolGovernance {
    pub(crate) status_terminality: V3HubResponseTerminality,
    pub(crate) tool_calls: Vec<V3HubResponseToolCall>,
}

pub(crate) fn inspect_v3_resp03_finish_reason(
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

pub(crate) fn build_v3_resp03_protocol_governance(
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

pub(crate) fn build_v3_responses_resp03_protocol_governance(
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
