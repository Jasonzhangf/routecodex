//! Tool-Thinking 投影：注册辅助字段（reason / goal_alignment_confidence）的解析、剥离、
//! 还原，以及 Anthropic / Responses 流事件的同规则映射。字段判定只读注册形状。

use serde::de::{MapAccess, Visitor};
use serde::{Deserialize, Deserializer};
use serde_json::{Map, Value};
use std::collections::BTreeSet;
use std::fmt;
use std::sync::Arc;

use super::*;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct V3ToolThinkingFields {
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
pub(crate) fn v3_custom_tool_thinking_wrapper_at_resp03(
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
pub(crate) fn recognized_v3_custom_tool_wrapper_input_at_resp03(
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

pub(crate) fn strip_v3_tool_thinking_fields_from_json_at_resp03(value: &mut Value) {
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

pub(crate) fn restore_v3_tool_thinking_custom_calls_at_resp03(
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

pub(crate) fn parse_v3_custom_tool_wrapper_for_resp03(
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
