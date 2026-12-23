use super::usage_normalization::project_v3_anthropic_usage_from_canonical;
use super::{
    project_v3_responses_reasoning_item_as_anthropic_content, V3AnthropicCodecError,
    V3HubProviderWireProtocol, V3HubTransportIntent,
};
use crate::protocol_tables::stage_tables::{run_stage, V3Stage, V3StageOperator};
use crate::protocol_tables::{map_value as table_map_value, V3TableDirection, V3TableKind};
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;

fn native_search_response_blocks(response: &Value) -> Result<Vec<Value>, V3AnthropicCodecError> {
    response
        .get("routecodex_chat_extension")
        .and_then(|extension| {
            extension.get(super::anthropic_codec::ANTHROPIC_NATIVE_SEARCH_BLOCKS_RESPONSE_EXTENSION)
        })
        .and_then(Value::as_str)
        .map(|blocks| {
            serde_json::from_str(blocks).map_err(|_| V3AnthropicCodecError::MalformedField {
                field: "native search blocks",
            })
        })
        .transpose()
        .map(Option::unwrap_or_default)
}

/// For a native Anthropic attempt projected back to Messages, the encoder has
/// already checked pairing. A lone server tool call is not a completed result.
pub(crate) fn anthropic_response_has_native_search_result(response: &Value) -> bool {
    native_search_response_blocks(response).is_ok_and(|blocks| {
        blocks
            .iter()
            .any(|record| record["block"]["type"] == "web_search_tool_result")
    })
}

pub fn project_v3_responses_json_as_anthropic_message(
    response: &Value,
) -> Result<Value, V3AnthropicCodecError> {
    project_responses_message_to_anthropic(response, Vec::new(), 0)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ResponsesOutputItemKind {
    Reasoning,
    FunctionCall,
    CustomToolCall,
    OutputText,
    Refusal,
    Message,
}

// @table:decisions object=ResponsesOutputItemKindTable module=anthropic-codec
const RESPONSES_OUTPUT_ITEM_KINDS: &[(&str, ResponsesOutputItemKind)] = &[
    ("reasoning", ResponsesOutputItemKind::Reasoning),
    ("function_call", ResponsesOutputItemKind::FunctionCall),
    ("custom_tool_call", ResponsesOutputItemKind::CustomToolCall),
    ("output_text", ResponsesOutputItemKind::OutputText),
    ("refusal", ResponsesOutputItemKind::Refusal),
    ("message", ResponsesOutputItemKind::Message),
];

fn responses_output_item_kind(item_type: Option<&str>) -> Option<ResponsesOutputItemKind> {
    routecodex_v3_config::table_fsm::select(RESPONSES_OUTPUT_ITEM_KINDS, |(candidate, _)| {
        Some(*candidate) == item_type
    })
    .map(|(_, kind)| *kind)
}

// @table:decisions object=ResponsesMessagePartTextFields module=anthropic-codec
const RESPONSES_MESSAGE_PART_TEXT_FIELDS: &[(&str, &str)] =
    &[("output_text", "text"), ("refusal", "refusal")];

fn responses_message_part_text(part: &Value) -> Option<&Value> {
    let part_type = part.get("type").and_then(Value::as_str)?;
    let (_, field) = routecodex_v3_config::table_fsm::select(
        RESPONSES_MESSAGE_PART_TEXT_FIELDS,
        |(candidate, _)| *candidate == part_type,
    )?;
    part.get(*field)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AnthropicContentBlockKind {
    Text,
    Thinking,
    RedactedThinking,
    Passthrough,
    ToolUse,
}

// @table:decisions object=AnthropicContentBlockSseKindTable module=anthropic-codec
const ANTHROPIC_CONTENT_BLOCK_SSE_KINDS: &[(&str, AnthropicContentBlockKind)] = &[
    ("text", AnthropicContentBlockKind::Text),
    ("thinking", AnthropicContentBlockKind::Thinking),
    (
        "redacted_thinking",
        AnthropicContentBlockKind::RedactedThinking,
    ),
    ("server_tool_use", AnthropicContentBlockKind::Passthrough),
    (
        "web_search_tool_result",
        AnthropicContentBlockKind::Passthrough,
    ),
    ("tool_use", AnthropicContentBlockKind::ToolUse),
];

fn anthropic_content_block_kind(part_type: Option<&str>) -> Option<AnthropicContentBlockKind> {
    routecodex_v3_config::table_fsm::select(ANTHROPIC_CONTENT_BLOCK_SSE_KINDS, |(candidate, _)| {
        Some(*candidate) == part_type
    })
    .map(|(_, kind)| *kind)
}

fn project_responses_message_to_anthropic(
    response: &Value,
    native_blocks: Vec<Value>,
    prior_output_items: usize,
) -> Result<Value, V3AnthropicCodecError> {
    let object = response
        .as_object()
        .ok_or(V3AnthropicCodecError::PayloadNotObject)?;
    let output = object
        .get("output")
        .and_then(Value::as_array)
        .ok_or(V3AnthropicCodecError::ContentNotArray)?;
    let mut content = Vec::new();
    let mut prior_blocks: usize = 0;
    let mut has_tool = false;
    for (index, item) in output.iter().enumerate() {
        match responses_output_item_kind(item.get("type").and_then(Value::as_str)) {
            Some(ResponsesOutputItemKind::Reasoning) => {
                content.push(project_v3_responses_reasoning_item_as_anthropic_content(
                    item,
                )?);
            }
            Some(ResponsesOutputItemKind::FunctionCall) => {
                has_tool = true;
                let input = parse_responses_function_call_arguments(item)?;
                content.push(json!({
                    "type":"tool_use",
                    "id":item.get("call_id").cloned().unwrap_or(Value::Null),
                    "name":item.get("name").cloned().unwrap_or(Value::Null),
                    "input":input
                }));
            }
            Some(ResponsesOutputItemKind::CustomToolCall) => {
                has_tool = true;
                let mut block = json!({
                    "type":"tool_use",
                    "id":item.get("call_id").or_else(|| item.get("id")).cloned().unwrap_or(Value::Null),
                    "name":item.get("name").cloned().unwrap_or(Value::Null),
                    "input":responses_custom_tool_call_input(item)?
                });
                let mut association = json!({
                    "responses_tool_call_type":"custom_tool_call",
                    "responses_custom_input_wrapped":!item.get("input").is_some_and(Value::is_object)
                });
                if let Some(id) = item.get("id") {
                    association["responses_item_id"] = id.clone();
                }
                if let Some(namespace) = item.get("namespace") {
                    association["responses_namespace"] = namespace.clone();
                }
                block["routecodex_chat_extension"] = association;
                content.push(block);
            }
            Some(ResponsesOutputItemKind::OutputText) => {
                if let Some(text) = item.get("text").and_then(Value::as_str) {
                    content.push(json!({"type":"text","text":text}));
                }
            }
            Some(ResponsesOutputItemKind::Refusal) => {
                if let Some(text) = item.get("refusal").and_then(Value::as_str) {
                    content.push(json!({"type":"text","text":text}));
                }
            }
            Some(ResponsesOutputItemKind::Message) => {
                if let Some(parts) = item.get("content").and_then(Value::as_array) {
                    for part in parts {
                        if let Some(text) =
                            responses_message_part_text(part).and_then(Value::as_str)
                        {
                            content.push(json!({"type":"text","text":text}));
                        }
                    }
                }
            }
            None => {}
        }
        if index + 1 == prior_output_items {
            prior_blocks = content.len();
        }
    }
    for record in native_blocks {
        if let (Some(index), Some(block)) = (record["index"].as_u64(), record.get("block")) {
            let position = prior_blocks.saturating_add(index as usize);
            content.insert(position.min(content.len()), block.clone());
        }
    }
    let response_id = object
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or("response");
    let operators = AnthropicResponseOutboundOperators {
        message_id: response_id.replacen("resp_", "msg_", 1),
        stop_reason: Value::String(
            responses_stop_reason_as_anthropic_stop_reason(object, has_tool).to_string(),
        ),
        content,
        usage: object
            .get("usage")
            .and_then(project_v3_anthropic_usage_from_canonical),
    };
    run_stage(V3Stage::ResponseOutbound, "anthropic", response, &operators).map_err(|_| {
        V3AnthropicCodecError::MalformedField {
            field: "response_outbound_stage_map",
        }
    })
}

struct AnthropicResponseOutboundOperators {
    message_id: String,
    stop_reason: Value,
    content: Vec<Value>,
    usage: Option<Value>,
}

impl V3StageOperator for AnthropicResponseOutboundOperators {
    fn apply(
        &self,
        operator: &str,
        _root: &Value,
        _source: Option<&Value>,
        output: &mut Map<String, Value>,
        _scratch: &mut BTreeMap<String, Value>,
    ) -> Result<(), String> {
        match operator {
            "anthropic.message_id" => {
                output.insert("id".to_string(), Value::String(self.message_id.clone()));
            }
            "anthropic.stop_reason" => {
                output.insert("stop_reason".to_string(), self.stop_reason.clone());
            }
            "anthropic.content" => {
                output.insert("content".to_string(), Value::Array(self.content.clone()));
            }
            "anthropic.usage" => {
                if let Some(usage) = &self.usage {
                    output.insert("usage".to_string(), usage.clone());
                }
            }
            other => {
                return Err(format!(
                    "unknown anthropic response outbound stage operator '{other}'"
                ));
            }
        }
        Ok(())
    }
}

pub fn project_v3_responses_json_as_anthropic_events(
    response: &Value,
) -> Result<Vec<Value>, V3AnthropicCodecError> {
    let message = project_v3_responses_json_as_anthropic_message(response)?;
    project_v3_anthropic_message_as_sse_events(&message)
}

/// Dispatch the client projection by the selected provider wire protocol.
///
/// The Anthropic entry serves any routed provider: `anthropic` and `responses`
/// providers carry the canonical Responses-shaped semantic payload (projected
/// via `project_v3_responses_json_as_anthropic_message`), while `openai_chat`
/// providers carry the raw `chat.completion` composite shape and need their own
/// Anthropic message projection. Non-OpenAiChat behavior is unchanged.
pub fn project_v3_anthropic_client_response_for_provider(
    semantic: &Value,
    provider_protocol: V3HubProviderWireProtocol,
    transport_intent: V3HubTransportIntent,
) -> Result<Value, V3AnthropicCodecError> {
    project_v3_anthropic_client_response_with_refill_prefix(
        semantic,
        provider_protocol,
        transport_intent,
        0,
    )
}

pub(super) fn project_v3_anthropic_client_response_with_refill_prefix(
    semantic: &Value,
    provider_protocol: V3HubProviderWireProtocol,
    transport_intent: V3HubTransportIntent,
    prior_output_items: usize,
) -> Result<Value, V3AnthropicCodecError> {
    let message = match provider_protocol {
        V3HubProviderWireProtocol::OpenAiChat => {
            project_v3_openai_chat_completion_as_anthropic_message(semantic)?
        }
        V3HubProviderWireProtocol::Anthropic => project_responses_message_to_anthropic(
            semantic,
            native_search_response_blocks(semantic)?,
            prior_output_items,
        )?,
        _ => project_v3_responses_json_as_anthropic_message(semantic)?,
    };
    match transport_intent {
        V3HubTransportIntent::Sse => {
            let client_events = project_v3_anthropic_message_as_sse_events(&message)?;
            Ok(project_v3_anthropic_client_events(client_events))
        }
        V3HubTransportIntent::Json => Ok(message),
    }
}

/// Project an OpenAI Chat `chat.completion` composite (JSON response or
/// materialized SSE) into an Anthropic client message.
pub fn project_v3_openai_chat_completion_as_anthropic_message(
    response: &Value,
) -> Result<Value, V3AnthropicCodecError> {
    let object = response
        .as_object()
        .ok_or(V3AnthropicCodecError::PayloadNotObject)?;
    let choices = object
        .get("choices")
        .and_then(Value::as_array)
        .ok_or(V3AnthropicCodecError::ContentNotArray)?;
    let choice = choices.first().cloned().unwrap_or_default();
    let message = choice.get("message").cloned().unwrap_or_default();
    let mut content = Vec::new();
    if let Some(thinking) = message
        .get("reasoning_content")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
    {
        content.push(json!({"type":"thinking","thinking":thinking}));
    }
    if let Some(text) = message
        .get("content")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
    {
        content.push(json!({"type":"text","text":text}));
    }
    if let Some(refusal) = message
        .get("refusal")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
    {
        content.push(json!({"type":"text","text":refusal}));
    }
    let tool_calls = message
        .get("tool_calls")
        .and_then(Value::as_array)
        .map(|calls| calls.to_vec())
        .unwrap_or_default();
    for tool_call in &tool_calls {
        let function = tool_call.get("function").cloned().unwrap_or_default();
        let input = parse_responses_function_call_arguments(&function)?;
        content.push(json!({
            "type":"tool_use",
            "id":tool_call.get("id").cloned().unwrap_or(Value::Null),
            "name":function.get("name").cloned().unwrap_or(Value::Null),
            "input":input
        }));
    }
    let response_id = object.get("id").and_then(Value::as_str).unwrap_or("record");
    let message_id = if let Some(id) = response_id.strip_prefix("chatcmpl-") {
        format!("msg_{id}")
    } else {
        format!("msg_{response_id}")
    };
    let mut message = json!({
        "id":message_id,
        "type":"message",
        "role":"assistant",
        "stop_reason":openai_chat_stop_reason_as_anthropic_stop_reason(&choice, &tool_calls),
        "content":content
    });
    if let Some(model) = object.get("model") {
        message["model"] = model.clone();
    }
    if let Some(usage) = object
        .get("usage")
        .and_then(project_v3_anthropic_usage_from_canonical)
    {
        message["usage"] = usage;
    }
    Ok(message)
}

fn openai_chat_stop_reason_as_anthropic_stop_reason(choice: &Value, tool_calls: &[Value]) -> Value {
    Value::String(match choice.get("finish_reason").and_then(Value::as_str) {
        Some("length" | "max_tokens" | "max_output_tokens") => "max_tokens".to_string(),
        Some("content_filter") => "refusal".to_string(),
        _ if !tool_calls.is_empty() => "tool_use".to_string(),
        _ => "end_turn".to_string(),
    })
}

pub fn project_v3_responses_error_as_anthropic_error(body: &[u8]) -> Value {
    match serde_json::from_slice::<Value>(body) {
        Ok(Value::Object(mut object)) if object.contains_key("error") => {
            object.insert("type".to_string(), Value::String("error".to_string()));
            Value::Object(object)
        }
        _ => {
            json!({"type":"error","error":{"type":"provider_error","message":"provider returned an unreadable error body"}})
        }
    }
}

pub fn project_v3_anthropic_client_events(client_events: Vec<Value>) -> Value {
    json!({"events":client_events})
}

fn project_v3_anthropic_message_as_sse_events(
    message: &Value,
) -> Result<Vec<Value>, V3AnthropicCodecError> {
    let object = message
        .as_object()
        .ok_or(V3AnthropicCodecError::PayloadNotObject)?;
    let content = object
        .get("content")
        .and_then(Value::as_array)
        .ok_or(V3AnthropicCodecError::ContentNotArray)?;
    let mut message_start = json!({
        "id": object.get("id").cloned().unwrap_or(Value::String("msg_anthropic_relay".to_string())),
        "type": object.get("type").cloned().unwrap_or(Value::String("message".to_string())),
        "role": object.get("role").cloned().unwrap_or(Value::String("assistant".to_string())),
        "content": []
    });
    if let Some(model) = object.get("model") {
        message_start["model"] = model.clone();
    }
    if let Some(usage) = object.get("usage") {
        message_start["usage"] = usage.clone();
    }
    let mut events = vec![json!({
        "event":"message_start",
        "data":{"type":"message_start","message":message_start}
    })];
    for (index, part) in content.iter().enumerate() {
        match anthropic_content_block_kind(part.get("type").and_then(Value::as_str)) {
            Some(AnthropicContentBlockKind::Text) => {
                let text = part.get("text").and_then(Value::as_str).unwrap_or("");
                events.push(json!({
                    "event":"content_block_start",
                    "data":{"type":"content_block_start","index":index,"content_block":{"type":"text","text":""}}
                }));
                if !text.is_empty() {
                    events.push(json!({
                        "event":"content_block_delta",
                        "data":{"type":"content_block_delta","index":index,"delta":{"type":"text_delta","text":text}}
                    }));
                }
                events.push(json!({
                    "event":"content_block_stop",
                    "data":{"type":"content_block_stop","index":index}
                }));
            }
            Some(AnthropicContentBlockKind::Thinking) => {
                let thinking = part
                    .get("thinking")
                    .and_then(Value::as_str)
                    .filter(|value| !value.is_empty())
                    .ok_or(V3AnthropicCodecError::MalformedField {
                        field: "reasoning content",
                    })?;
                events.push(json!({
                    "event":"content_block_start",
                    "data":{"type":"content_block_start","index":index,"content_block":{"type":"thinking","thinking":""}}
                }));
                if !thinking.is_empty() {
                    events.push(json!({
                        "event":"content_block_delta",
                        "data":{"type":"content_block_delta","index":index,"delta":{"type":"thinking_delta","thinking":thinking}}
                    }));
                }
                if let Some(signature) = optional_anthropic_reasoning_string(part, "signature")? {
                    events.push(json!({
                        "event":"content_block_delta",
                        "data":{"type":"content_block_delta","index":index,"delta":{"type":"signature_delta","signature":signature}}
                    }));
                }
                events.push(json!({
                    "event":"content_block_stop",
                    "data":{"type":"content_block_stop","index":index}
                }));
            }
            Some(AnthropicContentBlockKind::RedactedThinking) => {
                let data = part
                    .get("data")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .ok_or(V3AnthropicCodecError::MalformedField {
                        field: "reasoning content",
                    })?;
                events.push(json!({
                    "event":"content_block_start",
                    "data":{"type":"content_block_start","index":index,"content_block":{"type":"redacted_thinking","data":data}}
                }));
                events.push(json!({
                    "event":"content_block_stop",
                    "data":{"type":"content_block_stop","index":index}
                }));
            }
            Some(AnthropicContentBlockKind::Passthrough) => {
                events.push(json!({
                    "event":"content_block_start",
                    "data":{"type":"content_block_start","index":index,"content_block":part}
                }));
                events.push(json!({
                    "event":"content_block_stop",
                    "data":{"type":"content_block_stop","index":index}
                }));
            }
            Some(AnthropicContentBlockKind::ToolUse) => {
                let _id = part
                    .get("id")
                    .and_then(Value::as_str)
                    .filter(|value| !value.trim().is_empty())
                    .ok_or(V3AnthropicCodecError::MalformedField {
                        field: "tool_use id",
                    })?;
                let _name = part
                    .get("name")
                    .and_then(Value::as_str)
                    .filter(|value| !value.trim().is_empty())
                    .ok_or(V3AnthropicCodecError::MalformedField {
                        field: "tool_use name",
                    })?;
                let input =
                    part.get("input")
                        .cloned()
                        .ok_or(V3AnthropicCodecError::MalformedField {
                            field: "tool_use input",
                        })?;
                if !input.is_object() {
                    return Err(V3AnthropicCodecError::MalformedField {
                        field: "tool_use input",
                    });
                }
                let mut start_part = part.clone();
                start_part["input"] = json!({});
                events.push(json!({
                    "event":"content_block_start",
                    "data":{"type":"content_block_start","index":index,"content_block":start_part}
                }));
                events.push(json!({
                    "event":"content_block_delta",
                    "data":{"type":"content_block_delta","index":index,
                        "delta":{"type":"input_json_delta","partial_json":input.to_string()}}
                }));
                events.push(json!({
                    "event":"content_block_stop",
                    "data":{"type":"content_block_stop","index":index}
                }));
            }
            None => {
                return Err(V3AnthropicCodecError::MalformedField {
                    field: "content type",
                })
            }
        }
    }
    let mut terminal_delta = json!({
        "stop_reason": object.get("stop_reason").cloned().unwrap_or(Value::String("end_turn".to_string())),
        "stop_sequence": object.get("stop_sequence").cloned().unwrap_or(Value::Null)
    });
    if let Some(details) = object.get("stop_details") {
        terminal_delta["stop_details"] = details.clone();
    }
    events.push(json!({
        "event":"message_delta",
        "data":{
            "type":"message_delta",
            "delta":terminal_delta,
            "usage": object.get("usage").cloned().unwrap_or(Value::Object(serde_json::Map::new()))
        }
    }));
    events.push(json!({
        "event":"message_stop",
        "data":{"type":"message_stop"}
    }));
    Ok(events)
}

fn optional_anthropic_reasoning_string<'a>(
    part: &'a Value,
    key: &str,
) -> Result<Option<&'a str>, V3AnthropicCodecError> {
    let Some(value) = part.get(key) else {
        return Ok(None);
    };
    value
        .as_str()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(Some)
        .ok_or(V3AnthropicCodecError::MalformedField {
            field: "reasoning content",
        })
}

fn parse_responses_function_call_arguments(item: &Value) -> Result<Value, V3AnthropicCodecError> {
    let arguments = item.get("arguments");
    let unrepresentable = |reason: String| V3AnthropicCodecError::UnrepresentableToolArguments {
        arguments: arguments.cloned(),
        reason,
    };
    let input = match arguments {
        Some(Value::String(raw)) => serde_json::from_str::<Value>(raw)
            .map_err(|error| unrepresentable(error.to_string()))?,
        Some(value) => value.clone(),
        None => return Err(unrepresentable("arguments are missing".to_owned())),
    };
    if !input.is_object() {
        return Err(unrepresentable(
            "tool_use input requires a JSON object".to_owned(),
        ));
    }
    Ok(input)
}

fn responses_custom_tool_call_input(item: &Value) -> Result<Value, V3AnthropicCodecError> {
    match item.get("input") {
        Some(Value::Object(_)) => Ok(item.get("input").cloned().unwrap_or(Value::Null)),
        Some(Value::String(raw)) => Ok(json!({"input":raw})),
        Some(other) => Ok(json!({"input":other})),
        None => Err(V3AnthropicCodecError::UnrepresentableToolArguments {
            arguments: None,
            reason: "custom_tool_call input is missing".to_owned(),
        }),
    }
}

fn responses_stop_reason_as_anthropic_stop_reason(
    object: &serde_json::Map<String, Value>,
    has_tool: bool,
) -> &'static str {
    if object.get("stop_sequence").is_some_and(Value::is_string) {
        return "stop_sequence";
    }
    // responses finish_reason -> hub -> anthropic（查表；未命中走 status 分支，与原 match 兜底一致）
    if let Some(value) = object.get("finish_reason").and_then(Value::as_str) {
        if let Some(hub) = table_map_value(
            V3TableKind::FinishReason,
            "responses",
            value,
            V3TableDirection::Inbound,
        )
        .ok()
        .flatten()
        {
            if let Some(anthropic_value) = table_map_value(
                V3TableKind::FinishReason,
                "anthropic",
                hub,
                V3TableDirection::Outbound,
            )
            .ok()
            .flatten()
            {
                return anthropic_value;
            }
        }
    }
    match (
        object.get("status").and_then(Value::as_str),
        object
            .get("incomplete_details")
            .and_then(|details| details.get("reason"))
            .and_then(Value::as_str),
    ) {
        (Some("incomplete"), Some("content_filter")) => "refusal",
        (Some("incomplete"), Some("max_output_tokens")) => "max_tokens",
        (Some("in_progress"), _) => "pause_turn",
        _ if has_tool => "tool_use",
        _ => "end_turn",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn anthropic_tool_arguments_keep_complete_objects_and_original_unrepresentable_values() {
        for arguments in [
            json!("{\"q\":\" exact input \\n\"}"),
            json!({"q":" exact input \n"}),
            json!("{}"),
            json!({}),
        ] {
            let input =
                parse_responses_function_call_arguments(&json!({"arguments":arguments})).unwrap();
            let expected = if let Some(raw) = arguments.as_str() {
                serde_json::from_str::<Value>(raw).unwrap()
            } else {
                arguments.clone()
            };
            assert_eq!(input, expected);
        }
        for arguments in [
            None,
            Some(json!("{\"q\":")),
            Some(json!("")),
            Some(json!("[]")),
            Some(json!("null")),
            Some(json!("true")),
            Some(json!("7")),
            Some(json!([])),
            Some(Value::Null),
            Some(json!(true)),
            Some(json!(7)),
        ] {
            let item = arguments
                .as_ref()
                .map(|raw| json!({"arguments":raw}))
                .unwrap_or_else(|| json!({}));
            match parse_responses_function_call_arguments(&item).unwrap_err() {
                V3AnthropicCodecError::UnrepresentableToolArguments {
                    arguments: original,
                    reason,
                } => {
                    assert_eq!(original, arguments);
                    assert!(!reason.is_empty());
                }
                other => panic!("original arguments and cause must remain typed: {other:?}"),
            }
        }
    }

    #[test]
    fn responses_content_filter_projects_to_anthropic_refusal() {
        let message = project_v3_responses_json_as_anthropic_message(&json!({
            "id": "resp_filter",
            "status": "incomplete",
            "incomplete_details": {"reason": "content_filter"},
            "output": [],
        }))
        .expect("a legal Responses content_filter terminal must project");

        assert_eq!(message["stop_reason"], "refusal");
        assert_eq!(message["content"], json!([]));
    }

    #[test]
    fn responses_max_output_tokens_projects_to_anthropic_max_tokens() {
        let message = project_v3_responses_json_as_anthropic_message(&json!({
            "id": "resp_limit",
            "status": "incomplete",
            "incomplete_details": {"reason": "max_output_tokens"},
            "output": [],
        }))
        .expect("a legal Responses max_output_tokens terminal must project");

        assert_eq!(message["stop_reason"], "max_tokens");
    }

    #[test]
    fn responses_terminal_projection_preserves_content_filter_text_usage_and_tools() {
        for (status, reason, expected) in [
            ("completed", None, "end_turn"),
            ("incomplete", Some("content_filter"), "refusal"),
            ("incomplete", Some("max_output_tokens"), "max_tokens"),
            ("incomplete", Some("provider_specific_reason"), "end_turn"),
        ] {
            for with_tools in [false, true] {
                let mut response = json!({
                    "id":"resp_native", "model":"model", "status":status,
                    "output":[{"type":"message","role":"assistant","content":[
                        {"type":"output_text","text":" retained text "}
                    ]}],
                    "usage":{"input_tokens":3,"output_tokens":2,"total_tokens":5}
                });
                if let Some(reason) = reason {
                    response["incomplete_details"] = json!({"reason":reason});
                }
                if with_tools {
                    response["output"].as_array_mut().unwrap().push(json!({
                        "type":"function_call", "call_id":"call_native", "name":"lookup",
                        "arguments":"{\"q\":\"retained\"}"
                    }));
                }
                let message = project_v3_responses_json_as_anthropic_message(&response).unwrap();
                assert_eq!(
                    message["stop_reason"],
                    if with_tools && expected == "end_turn" {
                        "tool_use"
                    } else {
                        expected
                    }
                );
                assert_eq!(message["id"], "msg_native");
                assert_eq!(message["model"], "model");
                assert_eq!(message["content"][0]["text"], " retained text ");
                assert_eq!(message["usage"]["input_tokens"], 3);
                assert_eq!(message["usage"]["output_tokens"], 2);
                if with_tools {
                    assert_eq!(message["content"][1]["id"], "call_native");
                    assert_eq!(message["content"][1]["input"], json!({"q":"retained"}));
                }
                let events = project_v3_responses_json_as_anthropic_events(&response).unwrap();
                let terminal = events
                    .iter()
                    .find(|event| event["event"] == "message_delta")
                    .unwrap();
                assert_eq!(
                    terminal["data"]["delta"]["stop_reason"],
                    message["stop_reason"]
                );
                assert_eq!(response["status"], status);
                if let Some(reason) = reason {
                    assert_eq!(response["incomplete_details"]["reason"], reason);
                }
            }
        }
    }

    #[test]
    fn responses_refusal_projection_preserves_mixed_and_pure_refusal_text() {
        for with_text in [false, true] {
            let mut response = json!({
                "id":"resp_native", "status":"completed",
                "output":[{"type":"message","role":"assistant","content":[
                    {"type":"refusal","refusal":" NATIVE_REFUSAL "}
                ]}]
            });
            if with_text {
                response["output"][0]["content"]
                    .as_array_mut()
                    .unwrap()
                    .insert(0, json!({"type":"output_text","text":" retained text "}));
            }
            let message = project_v3_responses_json_as_anthropic_message(&response).unwrap();
            assert_eq!(
                message["content"].as_array().unwrap().len(),
                if with_text { 2 } else { 1 }
            );
            assert_eq!(
                message["content"][usize::from(with_text)]["text"],
                " NATIVE_REFUSAL "
            );
            if with_text {
                assert_eq!(message["content"][0]["text"], " retained text ");
            }
        }

        // Top-level Responses `{"type":"refusal","refusal":"..."}` item shape.
        for with_text in [false, true] {
            let mut response = json!({
                "id":"resp_top_refusal", "status":"completed",
                "output":[{"type":"refusal","refusal":" TOP_LEVEL_REFUSAL "}]
            });
            if with_text {
                response["output"]
                    .as_array_mut()
                    .unwrap()
                    .insert(0, json!({"type":"message","role":"assistant","content":[{"type":"output_text","text":" lead text "}]}));
            }
            let message = project_v3_responses_json_as_anthropic_message(&response).unwrap();
            assert_eq!(
                message["content"].as_array().unwrap().len(),
                if with_text { 2 } else { 1 }
            );
            assert_eq!(
                message["content"][usize::from(with_text)]["text"],
                " TOP_LEVEL_REFUSAL "
            );
        }
    }

    #[test]
    fn chat_wire_terminal_projection_preserves_native_consumer_incomplete_and_refusal() {
        for (case, finish, expected_stop) in [
            ("plain", "stop", "end_turn"),
            ("incomplete", "content_filter", "refusal"),
            ("refusal", "stop", "end_turn"),
        ] {
            let message = if case == "refusal" {
                json!({"role":"assistant","content":null,"refusal":"NATIVE_REFUSAL"})
            } else {
                json!({"role":"assistant","content":"NATIVE_OK"})
            };
            let response = json!({"id":"chat_native", "object":"chat.completion", "model":"model",
                "choices":[{"index":0,"message":message,"finish_reason":finish}],
                "usage":{"prompt_tokens":3,"completion_tokens":2,"total_tokens":5}});
            for intent in [V3HubTransportIntent::Json, V3HubTransportIntent::Sse] {
                let projected = project_v3_anthropic_client_response_for_provider(
                    &response,
                    V3HubProviderWireProtocol::OpenAiChat,
                    intent,
                )
                .unwrap();
                if intent == V3HubTransportIntent::Json {
                    assert_eq!(projected["stop_reason"], expected_stop);
                    assert_eq!(
                        projected["content"][0]["text"],
                        if case == "refusal" {
                            "NATIVE_REFUSAL"
                        } else {
                            "NATIVE_OK"
                        }
                    );
                    assert_eq!(projected["usage"]["input_tokens"], 3);
                    assert_eq!(projected["usage"]["output_tokens"], 2);
                } else {
                    let events = projected["events"].as_array().unwrap();
                    let terminal = events
                        .iter()
                        .find(|event| event["event"] == "message_delta")
                        .unwrap();
                    assert_eq!(terminal["data"]["delta"]["stop_reason"], expected_stop);
                }
            }
        }
    }

    #[test]
    fn chat_wire_projection_preserves_colocated_text_refusal_and_reasoning_verbatim() {
        for (thinking, text, refusal) in [
            (" reasoning \n", " partial answer ", " cannot continue "),
            (" \t", " \n", "\t "),
        ] {
            let mut response = json!({
                "id":"chatcmpl-mixed", "model":"model",
                "choices":[{"message":{
                    "role":"assistant", "reasoning_content":thinking,
                    "content":text, "refusal":refusal,
                    "tool_calls":[{"id":"call_mixed", "type":"function", "function":{
                        "name":"lookup", "arguments":"{\"q\":\"retained\"}"
                    }}]
                }, "finish_reason":"content_filter"}],
                "usage":{"prompt_tokens":3,"completion_tokens":2,"total_tokens":5}
            });
            let message = project_v3_openai_chat_completion_as_anthropic_message(&response)
                .expect("co-located Chat business fields must project");
            let tool = json!({
                "type":"tool_use", "id":"call_mixed", "name":"lookup",
                "input":{"q":"retained"}
            });
            assert_eq!(
                message["content"],
                json!([
                    {"type":"thinking","thinking":thinking},
                    {"type":"text","text":text},
                    {"type":"text","text":refusal},
                    tool
                ])
            );
            assert_eq!(message["id"], "msg_mixed");
            assert_eq!(message["model"], "model");
            assert_eq!(message["stop_reason"], "refusal");
            assert_eq!(message["usage"]["input_tokens"], 3);
            assert_eq!(message["usage"]["output_tokens"], 2);
            response["choices"][0]["message"]["reasoning_content"] = json!("");
            response["choices"][0]["message"]["content"] = json!("");
            response["choices"][0]["message"]["refusal"] = json!("");
            let empty = project_v3_openai_chat_completion_as_anthropic_message(&response)
                .expect("empty Chat strings must leave the tool intact");
            assert_eq!(empty["content"], json!([tool]));
        }
    }

    #[test]
    fn anthropic_sse_projection_frames_tool_input_as_delta_and_keeps_unknown_fields() {
        let input = json!({
            "command": "printf '%s' CLAUDE_TOOL_PROBE",
            "nested": {"values": [1, 2, 3]},
            "note": "  spaced \"quoted\" \\n "
        });
        let part = json!({
            "type": "tool_use",
            "id": "call_delta",
            "name": "lookup",
            "input": input,
            "cache_control": {"type": "ephemeral"},
            "vendor_unknown": {"retain": [true, null]}
        });
        let events = project_v3_anthropic_message_as_sse_events(&json!({
            "id":"msg_delta",
            "type":"message",
            "role":"assistant",
            "content":[part]
        }))
        .expect("complete tool input must project");

        let start = events
            .iter()
            .find(|event| event["data"]["type"] == "content_block_start")
            .expect("content block start");
        assert_eq!(start["data"]["index"], 0);
        assert_eq!(start["data"]["content_block"]["input"], json!({}));
        assert_eq!(start["data"]["content_block"]["id"], "call_delta");
        assert_eq!(start["data"]["content_block"]["name"], "lookup");
        assert_eq!(
            start["data"]["content_block"]["cache_control"],
            json!({"type":"ephemeral"}),
            "unknown metadata must survive the start clone"
        );
        assert_eq!(
            start["data"]["content_block"]["vendor_unknown"],
            json!({"retain":[true, null]})
        );

        let delta = events
            .iter()
            .find(|event| event["data"]["type"] == "content_block_delta")
            .expect("argument delta");
        assert_eq!(delta["data"]["index"], 0);
        assert_eq!(delta["data"]["delta"]["type"], "input_json_delta");
        assert_eq!(
            serde_json::from_str::<Value>(delta["data"]["delta"]["partial_json"].as_str().unwrap())
                .unwrap(),
            input
        );
        assert_eq!(
            events
                .iter()
                .filter(|event| event["data"]["type"] == "content_block_stop")
                .count(),
            1
        );
    }

    #[test]
    fn anthropic_sse_projection_rejects_tool_use_without_input() {
        let error = project_v3_anthropic_message_as_sse_events(&json!({
            "id":"msg_missing_input",
            "type":"message",
            "role":"assistant",
            "content":[{"type":"tool_use","id":"call_missing_input","name":"lookup"}]
        }))
        .expect_err("missing tool_use input must not be synthesized as an empty object");

        assert_eq!(
            error,
            V3AnthropicCodecError::MalformedField {
                field: "tool_use input"
            }
        );
    }
}
