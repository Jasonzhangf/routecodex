use super::{V3HubEntryProtocol, V3HubProviderWireProtocol, V3HubTransportIntent};
use crate::protocol_maps::{map_value as table_map_value, V3TableDirection, V3TableKind};
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;

const OPENAI_CHAT_RESPONSES_ITEM_EVENT_TYPES: &[(&str, bool)] = &[
    ("response.output_item.added", true),
    ("response.output_item.done", true),
];
const OPENAI_CHAT_TOOL_ARGUMENTS_EVENT_TYPES: &[(&str, bool)] = &[
    ("response.function_call_arguments.delta", true),
    ("response.function_call_arguments.done", true),
    ("response.custom_tool_call_input.delta", true),
    ("response.custom_tool_call_input.done", true),
];

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum V3OpenAiChatCodecError {
    #[error("OpenAI Chat codec accepts only the OpenAI Chat entry protocol")]
    EntryProtocolNotOpenAiChat,
    #[error("OpenAI Chat codec accepts only the OpenAI Chat provider protocol")]
    ProviderProtocolNotOpenAiChat,
    #[error("OpenAI Chat codec payload must be an object")]
    PayloadNotObject,
    #[error("OpenAI Chat request messages must be an array")]
    MessagesNotArray,
    #[error("OpenAI Chat response choices must be an array")]
    ChoicesNotArray,
    #[error("OpenAI Chat SSE event is malformed")]
    MalformedSseEvent,
    #[error("OpenAI Chat provider error requires error.message")]
    MalformedProviderError,
}

pub fn validate_v3_openai_chat_client_input_payload(
    payload: &Value,
    entry_protocol: V3HubEntryProtocol,
) -> Result<(), V3OpenAiChatCodecError> {
    if entry_protocol != V3HubEntryProtocol::OpenAiChat {
        return Err(V3OpenAiChatCodecError::EntryProtocolNotOpenAiChat);
    }
    validate_request(payload)
}

pub fn validate_v3_openai_chat_provider_response_payload(
    payload: &Value,
    provider_protocol: V3HubProviderWireProtocol,
    transport_intent: V3HubTransportIntent,
) -> Result<(), V3OpenAiChatCodecError> {
    if provider_protocol != V3HubProviderWireProtocol::OpenAiChat {
        return Err(V3OpenAiChatCodecError::ProviderProtocolNotOpenAiChat);
    }
    validate_response(payload, transport_intent)
}

pub(crate) use routecodex_v3_protocol_ir::openai_chat_response_outbound::{
    project_v3_openai_chat_client_response_from_canonical,
    project_v3_openai_chat_client_response_with_source_terminal, responses_as_chat_finish_reason,
};

/// Responses 语义 usage -> OpenAI Chat wire usage 唯一归一化入口（JSON 响应与
/// SSE 终帧共用；禁止在投影层各自复制一份转换）。
///
/// 输入侧语义判定与 `effective_input` / `cached` 推导唯一真源是
/// `routecodex_v3_protocol_ir::usage_normalization::split_v3_canonical_usage_cache`，本模块只做字段名投影。
pub(crate) use routecodex_v3_protocol_ir::usage_normalization::project_v3_chat_usage_from_canonical;

fn validate_request(payload: &Value) -> Result<(), V3OpenAiChatCodecError> {
    payload
        .get("messages")
        .and_then(Value::as_array)
        .ok_or(V3OpenAiChatCodecError::MessagesNotArray)?;
    Ok(())
}

fn validate_response(
    payload: &Value,
    transport: V3HubTransportIntent,
) -> Result<(), V3OpenAiChatCodecError> {
    match transport {
        V3HubTransportIntent::Json => validate_json_response(payload),
        V3HubTransportIntent::Sse => validate_sse_event(payload),
    }
}

fn validate_json_response(payload: &Value) -> Result<(), V3OpenAiChatCodecError> {
    if payload.get("error").is_some() {
        return validate_provider_error(payload);
    }
    let choices = payload
        .get("choices")
        .and_then(Value::as_array)
        .ok_or(V3OpenAiChatCodecError::ChoicesNotArray)?;
    for choice in choices {
        require_object(choice)?;
    }
    Ok(())
}

fn validate_sse_event(payload: &Value) -> Result<(), V3OpenAiChatCodecError> {
    let object = require_object(payload)?;
    if object.get("object").and_then(Value::as_str) != Some("chat.completion.chunk")
        || !matches!(object.get("choices"), Some(Value::Array(_)))
    {
        return Err(V3OpenAiChatCodecError::MalformedSseEvent);
    }
    Ok(())
}

fn validate_provider_error(payload: &Value) -> Result<(), V3OpenAiChatCodecError> {
    let valid = payload
        .get("error")
        .and_then(Value::as_object)
        .and_then(|error| error.get("message"))
        .and_then(Value::as_str)
        .is_some_and(|message| !message.is_empty());
    if valid {
        Ok(())
    } else {
        Err(V3OpenAiChatCodecError::MalformedProviderError)
    }
}

fn require_object(payload: &Value) -> Result<&Map<String, Value>, V3OpenAiChatCodecError> {
    payload
        .as_object()
        .ok_or(V3OpenAiChatCodecError::PayloadNotObject)
}

/// Responses 协议 SSE -> OpenAI Chat SSE 的流式转换器（provider 解耦）：
/// 客户端 Chat SSE 由本转换器生成，provider 的 responses SSE 事件
/// （response.created / output_text.delta / output_item.done / completed）
/// 逐帧映射为 chat.completion.chunk。已登记的 provider 扩展保留在
/// Chat chunk 的扩展字段中，其他未映射事件仍走错误路径。
pub(crate) struct V3OpenAiChatResponsesSseTransducer {
    phase: super::sse_terminal_fsm::V3UpstreamSseStreamPhase,
    pending_items: super::responses_sse_tree::V3ResponsesSseReducerState,
    emitted_items: BTreeMap<usize, Map<String, Value>>,
    summary_part_indices: BTreeMap<usize, u64>,
    response_id: Option<String>,
    model: Option<String>,
    tool_call_index: usize,
    emitted_tool_call: bool,
    include_usage: bool,
}

impl Default for V3OpenAiChatResponsesSseTransducer {
    fn default() -> Self {
        Self {
            phase: super::sse_terminal_fsm::V3UpstreamSseStreamPhase::AwaitingStart,
            pending_items: super::responses_sse_tree::V3ResponsesSseReducerState::default(),
            emitted_items: BTreeMap::new(),
            summary_part_indices: BTreeMap::new(),
            response_id: None,
            model: None,
            tool_call_index: 0,
            emitted_tool_call: false,
            include_usage: true,
        }
    }
}

impl V3OpenAiChatResponsesSseTransducer {
    pub(crate) fn new_with_usage_option(include_usage: bool) -> Self {
        Self {
            include_usage,
            ..Self::default()
        }
    }

    pub(crate) fn push_event(&mut self, event: Value) -> Result<Vec<Value>, String> {
        let object = event
            .as_object()
            .ok_or_else(|| "Responses SSE event must be an object".to_string())?;
        let event_type = object
            .get("type")
            .and_then(Value::as_str)
            .ok_or_else(|| "Responses SSE event is missing type".to_string())?;
        if self.phase.is_terminal() {
            return Ok(Vec::new());
        }
        let has_item = object.get("item").is_some_and(Value::is_object);
        if (has_item
            && routecodex_v3_config::table_fsm::contains_key(
                OPENAI_CHAT_RESPONSES_ITEM_EVENT_TYPES,
                event_type,
            ))
            || routecodex_v3_config::table_fsm::contains_key(
                OPENAI_CHAT_TOOL_ARGUMENTS_EVENT_TYPES,
                event_type,
            )
        {
            self.pending_items
                .apply_event(&event)
                .map_err(|error| error.to_string())?;
        }
        match event_type {
            "response.created" => {
                if !matches!(
                    self.phase,
                    super::sse_terminal_fsm::V3UpstreamSseStreamPhase::AwaitingStart
                ) {
                    return Err("Responses SSE emitted duplicate response.created".to_string());
                }
                let plan = super::sse_terminal_fsm::evaluate_upstream_sse_transition(
                    self.phase,
                    super::sse_terminal_fsm::V3UpstreamSseStreamOp::ReceiveStart,
                    &super::sse_terminal_fsm::V3UpstreamSseOpContext {
                        protocol: super::sse_terminal_fsm::V3UpstreamSseProtocol::Responses,
                        observed_terminal: None,
                    },
                )?;
                self.phase =
                    super::sse_terminal_fsm::apply_upstream_sse_transition(self.phase, &plan);
                let response = object.get("response").and_then(Value::as_object);
                self.response_id = response
                    .and_then(|response| response.get("id"))
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                self.model = response
                    .and_then(|response| response.get("model"))
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                Ok(vec![self.chunk(json!({"role": "assistant"}), None)])
            }
            "response.in_progress" => {
                // Official Responses SSE streams emit response.in_progress after
                // response.created as a status transition. It is idempotent here:
                // it starts the response when it arrives first (some implementations
                // emit no created event) and otherwise carries no output.
                if matches!(
                    self.phase,
                    super::sse_terminal_fsm::V3UpstreamSseStreamPhase::AwaitingStart
                ) {
                    let plan = super::sse_terminal_fsm::evaluate_upstream_sse_transition(
                        self.phase,
                        super::sse_terminal_fsm::V3UpstreamSseStreamOp::ReceiveStart,
                        &super::sse_terminal_fsm::V3UpstreamSseOpContext {
                            protocol: super::sse_terminal_fsm::V3UpstreamSseProtocol::Responses,
                            observed_terminal: None,
                        },
                    )?;
                    self.phase =
                        super::sse_terminal_fsm::apply_upstream_sse_transition(self.phase, &plan);
                    let response = object.get("response").and_then(Value::as_object);
                    self.response_id = response
                        .and_then(|response| response.get("id"))
                        .and_then(Value::as_str)
                        .map(str::to_owned);
                    self.model = response
                        .and_then(|response| response.get("model"))
                        .and_then(Value::as_str)
                        .map(str::to_owned);
                    return Ok(vec![self.chunk(json!({"role": "assistant"}), None)]);
                }
                Ok(Vec::new())
            }
            "response.output_text.delta" => {
                let delta = object
                    .get("delta")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                if delta.is_empty() {
                    return Ok(Vec::new());
                }
                self.record_delta(object, "content", delta);
                Ok(vec![self.chunk(json!({"content": delta}), None)])
            }
            "response.refusal.delta" => {
                let delta = object
                    .get("delta")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                if delta.is_empty() {
                    return Ok(Vec::new());
                }
                self.record_delta(object, "refusal", delta);
                Ok(vec![self.chunk(json!({"refusal": delta}), None)])
            }
            "response.output_item.done" => {
                let Some(item) = object.get("item").and_then(Value::as_object) else {
                    return Ok(Vec::new());
                };
                let index = object
                    .get("output_index")
                    .and_then(Value::as_u64)
                    .map(|index| index as usize)
                    .unwrap_or(self.tool_call_index);
                self.output_item_chunks(index, &Value::Object(item.clone()))
            }
            "response.completed" => {
                let plan = super::sse_terminal_fsm::evaluate_upstream_sse_transition(
                    self.phase,
                    super::sse_terminal_fsm::V3UpstreamSseStreamOp::ObserveTerminal,
                    &super::sse_terminal_fsm::V3UpstreamSseOpContext {
                        protocol: super::sse_terminal_fsm::V3UpstreamSseProtocol::Responses,
                        observed_terminal: Some(
                            super::sse_terminal_fsm::V3UpstreamSseTerminalKind::Completed,
                        ),
                    },
                )?;
                self.phase =
                    super::sse_terminal_fsm::apply_upstream_sse_transition(self.phase, &plan);
                let response = object.get("response").and_then(Value::as_object);
                let mut chunks = self.terminal_output_chunks(response)?;
                // A response.completed event is the Responses protocol's own
                // completion witness even when the nested response omits the
                // repeated status field. An explicit nested non-stop,
                // incomplete or failure reason still takes precedence.
                let reason = response
                    .and_then(|response| response.get("incomplete_details"))
                    .and_then(Value::as_object)
                    .and_then(|details| details.get("reason"))
                    .and_then(Value::as_str)
                    .or_else(|| {
                        object
                            .get("incomplete_details")
                            .and_then(Value::as_object)
                            .and_then(|details| details.get("reason"))
                            .and_then(Value::as_str)
                    });
                let failed = response
                    .and_then(|response| response.get("status"))
                    .and_then(Value::as_str)
                    .is_some_and(|status| status == "failed" || status == "cancelled");
                let explicit_non_stop = response
                    .and_then(|response| response.get("status"))
                    .and_then(Value::as_str)
                    .is_some_and(|status| status == "incomplete");
                let completed = !failed
                    && !explicit_non_stop
                    && (response
                        .and_then(|response| response.get("status"))
                        .and_then(Value::as_str)
                        != Some("in_progress"))
                    && reason.is_none();
                let finish_reason =
                    responses_as_chat_finish_reason(self.emitted_tool_call, completed, reason);
                chunks.push(self.chunk(json!({}), finish_reason));
                if let Some(usage) = response.and_then(|response| response.get("usage")) {
                    if let Some(chunk) = self.usage_chunk(usage) {
                        chunks.push(chunk);
                    }
                }
                Ok(chunks)
            }
            // Share JSON terminal mapping. Preserve opaque reasons and absence;
            // a transport terminal never invents a business stop reason.
            "response.incomplete" => {
                let plan = super::sse_terminal_fsm::evaluate_upstream_sse_transition(
                    self.phase,
                    super::sse_terminal_fsm::V3UpstreamSseStreamOp::ObserveTerminal,
                    &super::sse_terminal_fsm::V3UpstreamSseOpContext {
                        protocol: super::sse_terminal_fsm::V3UpstreamSseProtocol::Responses,
                        observed_terminal: Some(
                            super::sse_terminal_fsm::V3UpstreamSseTerminalKind::Incomplete,
                        ),
                    },
                )?;
                self.phase =
                    super::sse_terminal_fsm::apply_upstream_sse_transition(self.phase, &plan);
                let response = object.get("response").and_then(Value::as_object);
                let reason = object
                    .get("incomplete_details")
                    .and_then(Value::as_object)
                    .and_then(|details| details.get("reason"))
                    .and_then(Value::as_str)
                    .or_else(|| {
                        response
                            .and_then(|response| response.get("incomplete_details"))
                            .and_then(Value::as_object)
                            .and_then(|details| details.get("reason"))
                            .and_then(Value::as_str)
                    });
                let mut chunks = self.terminal_output_chunks(response)?;
                let finish_reason =
                    responses_as_chat_finish_reason(self.emitted_tool_call, false, reason);
                chunks.push(self.chunk(json!({}), finish_reason));
                if let Some(usage) = response.and_then(|response| response.get("usage")) {
                    if let Some(chunk) = self.usage_chunk(usage) {
                        chunks.push(chunk);
                    }
                }
                Ok(chunks)
            }
            // 事件通知/参数收口帧由 Responses 语义层消费；Chat 投影没有
            // 对应的独立 chunk，但必须接受它们，直到 response.completed。
            "response.output_item.added"
            | "response.content_part.added"
            | "response.content_part.done"
            | "response.output_text.done"
            | "response.output_text.annotation.added"
            | "response.function_call_arguments.delta"
            | "response.function_call_arguments.done"
            | "response.reasoning_text.done"
            | "response.reasoning_summary_part.added"
            | "response.reasoning_summary_part.done"
            | "response.reasoning_summary_text.done"
            | "response.reasoning_signature.delta"
            | "response.reasoning_image.delta"
            | "response.custom_tool_call_input.delta"
            | "response.custom_tool_call_input.done"
            | "response.refusal.done"
            | "response.web_search_call.in_progress"
            | "response.web_search_call.searching"
            | "response.web_search_call.completed"
            | "response.file_search_call.in_progress"
            | "response.file_search_call.searching"
            | "response.file_search_call.completed"
            | "response.mcp_call.in_progress"
            | "response.mcp_call.arguments.delta"
            | "response.mcp_call.arguments.done"
            | "response.mcp_call.completed"
            | "response.computer_call.in_progress"
            | "response.computer_call_output.in_progress"
            | "response.computer_call_output.completed"
            | "response.code_interpreter_call.in_progress"
            | "response.code_interpreter_call_code.delta"
            | "response.code_interpreter_call_code.done"
            | "response.code_interpreter_call.completed"
            | "response.image_generation_call.in_progress"
            | "response.image_generation_call.partial_image"
            | "response.image_generation_call.completed"
            | "response.audio.delta"
            | "response.audio.done"
            | "response.audio_transcript.delta"
            | "response.audio_transcript.done"
            | "response.requires_action"
            | "response.done" => Ok(Vec::new()),
            // reasoning 内容必须投影给客户端（与 Anthropic thinking_delta 投影
            // reasoning_content 一致）：reasoning-only 响应不得被当作空响应丢弃。
            "response.reasoning_summary_text.delta" | "response.reasoning_text.delta" => {
                let delta = object
                    .get("delta")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                if delta.is_empty() {
                    return Ok(Vec::new());
                }
                let mut delta = delta.to_owned();
                if event_type == "response.reasoning_summary_text.delta" {
                    let index = object
                        .get("output_index")
                        .and_then(Value::as_u64)
                        .unwrap_or(0) as usize;
                    let part = object
                        .get("summary_index")
                        .and_then(Value::as_u64)
                        .unwrap_or(0);
                    let previous = self.summary_part_indices.insert(index, part);
                    if previous.is_some_and(|previous| previous != part)
                        && self
                            .emitted_items
                            .get(&index)
                            .and_then(|item| item.get("reasoning_content"))
                            .and_then(Value::as_str)
                            .is_some_and(|text| !text.is_empty())
                    {
                        delta.insert(0, '\n');
                    }
                }
                self.record_delta(object, "reasoning_content", &delta);
                Ok(vec![self.chunk(json!({"reasoning_content": delta}), None)])
            }
            other if super::is_v3_cross_protocol_anthropic_sse_event_type(other) => Err(format!(
                "Responses SSE stream received cross-protocol Anthropic event {other:?}"
            )),
            other => {
                let Some(extension) = table_map_value(
                    V3TableKind::ProviderResponseEvent,
                    "responses",
                    other,
                    V3TableDirection::Inbound,
                )?
                else {
                    eprintln!(
                        "[v3-sse-warning] protocol=responses stage=openai_chat_responses_sse_transducer event_type={other:?} reason=unregistered_event_ignored"
                    );
                    return Ok(Vec::new());
                };
                let mut chunk = self.chunk(json!({}), None);
                chunk[extension] = event;
                Ok(vec![chunk])
            }
        }
    }

    pub(crate) fn finish(&self) -> Result<(), String> {
        if !self.phase.is_terminal() {
            return Err("Responses SSE ended without response.completed".to_string());
        }
        Ok(())
    }

    fn record_delta(&mut self, event: &Map<String, Value>, field: &str, delta: &str) {
        let index = event
            .get("output_index")
            .and_then(Value::as_u64)
            .unwrap_or(0) as usize;
        let item = self.emitted_items.entry(index).or_default();
        let text = item
            .entry(field)
            .or_insert_with(|| Value::String(String::new()));
        if let Value::String(text) = text {
            text.push_str(delta);
        }
    }

    // Full items and terminal output use the JSON projection owner. Keep each
    // output index separate so an earlier tool or text delta cannot hide another item.
    fn terminal_output_chunks(
        &mut self,
        response: Option<&Map<String, Value>>,
    ) -> Result<Vec<Value>, String> {
        let Some(response) = response else {
            return Ok(Vec::new());
        };
        if self.response_id.is_none() {
            self.response_id = response
                .get("id")
                .and_then(Value::as_str)
                .map(str::to_owned);
        }
        if self.model.is_none() {
            self.model = response
                .get("model")
                .and_then(Value::as_str)
                .map(str::to_owned);
        }
        // A terminal may omit output already carried by item/argument events.
        // The same typed reducer owns that assembly; a present empty output
        // remains empty rather than being filled from earlier progress.
        let output = if let Some(output) = response.get("output") {
            output.as_array().cloned().unwrap_or_default()
        } else {
            self.pending_items
                .items
                .iter()
                .map(|item| item.item().to_normalized_value())
                .collect()
        };
        let mut chunks = Vec::new();
        for (index, item) in output.iter().enumerate() {
            let index = item
                .get("output_index")
                .and_then(Value::as_u64)
                .map(|index| index as usize)
                .unwrap_or(index);
            chunks.extend(self.output_item_chunks(index, item)?);
        }
        Ok(chunks)
    }

    fn output_item_chunks(&mut self, index: usize, item: &Value) -> Result<Vec<Value>, String> {
        let projected = project_v3_openai_chat_client_response_from_canonical(
            &json!({"status":"completed", "output":[item]}),
        )?;
        let mut message = projected["choices"][0]["message"].clone();
        let emitted = self.emitted_items.entry(index).or_default();
        for field in ["content", "refusal", "reasoning_content"] {
            if let Some(full) = message[field].as_str() {
                let prior = emitted
                    .get(field)
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let remaining = full.strip_prefix(prior).unwrap_or(full).to_owned();
                emitted.insert(field.to_owned(), Value::String(full.to_owned()));
                message.as_object_mut().unwrap().remove(field);
                if !remaining.is_empty() {
                    message[field] = Value::String(remaining);
                }
            } else {
                message.as_object_mut().unwrap().remove(field);
            }
        }
        if emitted.contains_key("tool_calls") {
            message.as_object_mut().unwrap().remove("tool_calls");
        }
        if let Some(calls) = message.get_mut("tool_calls").and_then(Value::as_array_mut) {
            for call in calls {
                call["index"] = Value::from(self.tool_call_index);
                self.tool_call_index += 1;
                self.emitted_tool_call = true;
            }
            emitted.insert("tool_calls".to_owned(), Value::Bool(true));
        }
        if ["content", "refusal", "reasoning_content", "tool_calls"]
            .into_iter()
            .any(|field| message.get(field).is_some())
        {
            Ok(vec![self.chunk(message, None)])
        } else {
            Ok(Vec::new())
        }
    }

    fn chunk(&self, delta: Value, finish_reason: Option<&str>) -> Value {
        let mut chunk = Map::new();
        chunk.insert(
            "id".to_string(),
            self.response_id
                .clone()
                .map(Value::String)
                .unwrap_or(Value::Null),
        );
        chunk.insert(
            "object".to_string(),
            Value::String("chat.completion.chunk".to_string()),
        );
        if let Some(model) = &self.model {
            chunk.insert("model".to_string(), Value::String(model.clone()));
        }
        let finish = finish_reason
            .map(|reason| Value::String(reason.to_string()))
            .unwrap_or(Value::Null);
        chunk.insert(
            "choices".to_string(),
            json!([{"index": 0, "delta": delta, "finish_reason": finish}]),
        );
        Value::Object(chunk)
    }

    fn usage_chunk(&self, usage: &Value) -> Option<Value> {
        if !self.include_usage {
            return None;
        }
        let normalized = project_v3_chat_usage_from_canonical(usage)?;
        let mut chunk = self.chunk(json!({}), None);
        let object = chunk.as_object_mut()?;
        object.insert("choices".to_string(), Value::Array(Vec::new()));
        object.insert("usage".to_string(), normalized);
        Some(chunk)
    }
}
