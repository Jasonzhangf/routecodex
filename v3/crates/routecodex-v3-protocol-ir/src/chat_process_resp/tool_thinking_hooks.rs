//! Pure request-side tool-thinking schema/hook protocol logic.

use routecodex_v3_config::table_fsm;
use serde_json::{json, Value};
use std::collections::BTreeSet;

const TOOL_THINKING_CONTINUATION_OUTPUT_TYPES: &[(&str, bool)] = &[
    ("function_call_output", true),
    ("custom_tool_call_output", true),
    ("tool_call_output", true),
];
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ToolThinkingTurnContext {
    enabled: bool,
    original_custom_tool_names: BTreeSet<String>,
}

impl ToolThinkingTurnContext {
    pub fn disabled() -> Self {
        Self::default()
    }
    pub fn enabled(original_custom_tool_names: BTreeSet<String>) -> Self {
        Self {
            enabled: true,
            original_custom_tool_names,
        }
    }
    pub fn enabled_flag(&self) -> bool {
        self.enabled
    }
    pub fn original_custom_tool_names(&self) -> Option<&BTreeSet<String>> {
        self.enabled.then_some(&self.original_custom_tool_names)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ToolThinkingSchemaError {
    #[error("tool-thinking schema is invalid: {reason}")]
    SchemaInvalid { reason: String },
    #[error("current-turn payload boundary is invalid: start {start}, len {len}")]
    CurrentPayloadBoundaryInvalid { start: usize, len: usize },
}

pub fn compile_tool_thinking_turn_context(
    payload: &mut Value,
    current_payload_start: usize,
    enabled: bool,
) -> Result<ToolThinkingTurnContext, ToolThinkingSchemaError> {
    if !enabled || payload.get("contents").is_some() || payload.get("system_instruction").is_some()
    {
        return Ok(ToolThinkingTurnContext::disabled());
    }
    inject_tool_thinking_fields_into_tool_schemas(payload)
        .map_err(|reason| ToolThinkingSchemaError::SchemaInvalid { reason })?;
    let original_custom_tool_names = wrap_custom_tools_at_req04(payload)?;
    if let Some(messages) = payload.get("messages").and_then(Value::as_array) {
        if current_payload_start > messages.len() {
            return Err(ToolThinkingSchemaError::CurrentPayloadBoundaryInvalid {
                start: current_payload_start,
                len: messages.len(),
            });
        }
    }
    Ok(ToolThinkingTurnContext::enabled(original_custom_tool_names))
}

fn wrap_custom_tools_at_req04(
    payload: &mut Value,
) -> Result<BTreeSet<String>, ToolThinkingSchemaError> {
    let Some(tools) = payload.get_mut("tools").and_then(Value::as_array_mut) else {
        return Ok(BTreeSet::new());
    };
    let mut names = BTreeSet::new();
    for (index, tool) in tools.iter_mut().enumerate() {
        let Some(row) = tool.as_object() else {
            continue;
        };
        if row.get("type").and_then(Value::as_str) != Some("custom") {
            continue;
        }
        let name = row
            .get("name")
            .and_then(Value::as_str)
            .filter(|value| !value.trim().is_empty())
            .ok_or_else(|| ToolThinkingSchemaError::SchemaInvalid {
                reason: format!("custom tool at $.tools[{index}] has no non-empty name"),
            })?
            .to_string();
        if name.eq_ignore_ascii_case("apply_patch") {
            continue;
        }
        let mut function = serde_json::Map::new();
        function.insert("name".to_string(), Value::String(name.clone()));
        if let Some(description) = row.get("description") {
            function.insert("description".to_string(), description.clone());
        }
        function.insert(
            "parameters".to_string(),
            json!({
                "type":"object",
                "properties":{
                    "input":{"type":"string"},
                    "reason":{"type":"string","minLength":1,"maxLength":50},
                    "goal_alignment_confidence":{"type":"integer","minimum":0,"maximum":100}
                },
                "required":["input","reason","goal_alignment_confidence"],
                "additionalProperties":false
            }),
        );
        *tool = json!({"type":"function","function":function});
        names.insert(name);
    }
    Ok(names)
}
pub fn current_payload_start(payload: &Value) -> Result<usize, String> {
    for field in ["messages", "input"] {
        let Some(items) = payload.get(field).and_then(Value::as_array) else {
            continue;
        };
        return items
            .iter()
            .rposition(|item| item.get("role").and_then(Value::as_str) == Some("user"))
            .ok_or_else(|| format!("Responses {field} array has no current user message"));
    }
    Ok(0)
}
pub fn is_output_continuation(payload: &Value) -> bool {
    payload
        .get("input")
        .and_then(Value::as_array)
        .is_some_and(|items| {
            !items.is_empty()
                && items.iter().all(|item| {
                    item.get("type")
                        .and_then(Value::as_str)
                        .is_some_and(|kind| {
                            table_fsm::contains_key(TOOL_THINKING_CONTINUATION_OUTPUT_TYPES, kind)
                        })
                })
        })
}
fn inject_tool_thinking_fields_into_tool_schemas(payload: &mut Value) -> Result<(), String> {
    let Some(tools) = payload.get_mut("tools").and_then(Value::as_array_mut) else {
        return Ok(());
    };
    for tool in tools {
        inject_tool_thinking_fields_into_tool(tool)?;
    }
    Ok(())
}
fn inject_tool_thinking_fields_into_tool(tool: &mut Value) -> Result<(), String> {
    for field in ["input_schema", "parameters"] {
        if let Some(schema) = tool.get_mut(field) {
            inject_tool_thinking_fields_into_schema(schema)?;
        }
    }
    if let Some(schema) = tool
        .get_mut("function")
        .and_then(Value::as_object_mut)
        .and_then(|function| function.get_mut("parameters"))
    {
        inject_tool_thinking_fields_into_schema(schema)?;
    }
    Ok(())
}
fn inject_tool_thinking_fields_into_schema(schema: &mut Value) -> Result<(), String> {
    let Some(schema) = schema.as_object_mut() else {
        return Err("tool-thinking schema must be an object".to_string());
    };
    if let Some(properties) = schema.get("properties") {
        let properties = properties
            .as_object()
            .ok_or_else(|| "tool-thinking schema properties must be an object".to_string())?;
        if properties.contains_key("reason") || properties.contains_key("goal_alignment_confidence")
        {
            return Ok(());
        }
    }
    if let Some(required) = schema.get("required") {
        if !required.is_array() {
            return Err("tool-thinking schema required must be an array".to_string());
        }
    }
    if !schema.contains_key("properties") {
        schema.insert("properties".to_string(), json!({}));
    }
    if !schema.contains_key("required") {
        schema.insert("required".to_string(), json!([]));
    }
    let properties = schema
        .get_mut("properties")
        .and_then(Value::as_object_mut)
        .expect("validated properties");
    properties.insert(
        "reason".to_string(),
        json!({"type":"string","minLength":1,"maxLength":50}),
    );
    properties.insert(
        "goal_alignment_confidence".to_string(),
        json!({"type":"integer","minimum":0,"maximum":100}),
    );
    let required = schema
        .get_mut("required")
        .and_then(Value::as_array_mut)
        .expect("validated required");
    for field in ["reason", "goal_alignment_confidence"] {
        if !required.iter().any(|value| value.as_str() == Some(field)) {
            required.push(Value::String(field.to_string()));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn disabled_when_payload_already_carries_contents_or_system_instruction() {
        let mut payload = json!({"contents": [{"role": "user", "parts": ["hi"]}]});
        let context = compile_tool_thinking_turn_context(&mut payload, 0, true).unwrap();
        assert!(!context.enabled_flag());

        let mut payload = json!({"system_instruction": "be brief"});
        let context = compile_tool_thinking_turn_context(&mut payload, 0, true).unwrap();
        assert!(!context.enabled_flag());
    }

    #[test]
    fn injects_reason_fields_into_function_and_custom_tool_schemas() {
        let mut payload = json!({
            "tools": [
                {"type": "function", "name": "bash", "parameters": {"type": "object", "properties": {"command": {"type": "string"}}}},
                {"type": "custom", "name": "lookup", "description": "find things"}
            ]
        });
        let context = compile_tool_thinking_turn_context(&mut payload, 0, true).unwrap();
        assert!(context.enabled_flag());
        let function = &payload["tools"][0]["parameters"];
        assert_eq!(function["properties"]["reason"]["type"], json!("string"));
        assert_eq!(
            function["properties"]["goal_alignment_confidence"]["type"],
            json!("integer")
        );
        assert!(function["required"]
            .as_array()
            .unwrap()
            .contains(&json!("reason")));
        // The custom tool was wrapped into a function carrying the wrapper schema.
        let wrapped = &payload["tools"][1];
        assert_eq!(wrapped["type"], json!("function"));
        assert_eq!(wrapped["function"]["name"], json!("lookup"));
        assert_eq!(
            wrapped["function"]["parameters"]["properties"]["reason"]["type"],
            json!("string")
        );
        assert_eq!(
            context.original_custom_tool_names(),
            Some(&BTreeSet::from(["lookup".to_string()]))
        );
    }

    #[test]
    fn skips_apply_patch_custom_tool_wrapping() {
        let mut payload = json!({
            "tools": [{"type": "custom", "name": "apply_patch", "description": "patch"}]
        });
        let context = compile_tool_thinking_turn_context(&mut payload, 0, true).unwrap();
        assert!(context.enabled_flag());
        assert_eq!(payload["tools"][0]["type"], json!("custom"));
        assert!(context.original_custom_tool_names().unwrap().is_empty());
    }

    #[test]
    fn boundary_error_when_start_exceeds_message_count() {
        let mut payload = json!({"messages": [{"role": "user", "content": "hi"}]});
        let error = compile_tool_thinking_turn_context(&mut payload, 5, true).unwrap_err();
        assert!(matches!(
            error,
            ToolThinkingSchemaError::CurrentPayloadBoundaryInvalid { start: 5, len: 1 }
        ));
    }

    #[test]
    fn current_payload_start_picks_last_user_message() {
        let payload = json!({"messages": [
            {"role": "system", "content": "s"},
            {"role": "user", "content": "first"},
            {"role": "assistant", "content": "a"},
            {"role": "user", "content": "second"}
        ]});
        assert_eq!(current_payload_start(&payload).unwrap(), 3);

        let payload = json!({"input": [{"role": "user", "content": "only"}]});
        assert_eq!(current_payload_start(&payload).unwrap(), 0);

        let payload = json!({"messages": [{"role": "assistant", "content": "no user"}]});
        assert!(current_payload_start(&payload).is_err());
    }

    #[test]
    fn classifies_tool_output_continuation_inputs() {
        let continuation = json!({"input": [
            {"type": "function_call_output", "call_id": "call_1", "output": "ok"},
            {"type": "tool_call_output", "output": "more"}
        ]});
        assert!(is_output_continuation(&continuation));

        let mixed = json!({"input": [
            {"type": "function_call_output", "output": "ok"},
            {"type": "message", "content": "hi"}
        ]});
        assert!(!is_output_continuation(&mixed));

        let empty = json!({"input": []});
        assert!(!is_output_continuation(&empty));
    }
}
