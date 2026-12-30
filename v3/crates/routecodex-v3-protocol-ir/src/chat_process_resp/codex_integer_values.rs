//! Registered Codex tool integer-value normalization at Resp03.

use super::governed::parse_resp03_unambiguous_object;
use crate::responses_request_inbound::is_registered_codex_tool_schema;
use routecodex_v3_config::table_fsm;
use serde_json::Value;

fn safe_unsigned_integer(value: &Value) -> Option<u64> {
    let number = value.as_number()?;
    if let Some(integer) = number.as_u64() {
        return Some(integer);
    }
    let float = number.as_f64().filter(|_| number.is_f64())?;
    (float.is_finite() && (0.0..=9_007_199_254_740_991.0).contains(&float) && float.fract() == 0.0)
        .then_some(float as u64)
}
pub fn normalize_codex_integer_tool_values_at_resp03(request: &Value, response: &mut Value) {
    let Some(tools) = request.get("tools").and_then(Value::as_array) else {
        return;
    };
    let Some(output) = response.get_mut("output").and_then(Value::as_array_mut) else {
        return;
    };
    for item in output {
        if item.get("type").and_then(Value::as_str) != Some("function_call") {
            continue;
        }
        let Some(name) = item.get("name").and_then(Value::as_str) else {
            continue;
        };
        let (property_names, required_names, integer_fields): (&[&str], &[&str], &[&str]) =
            match name {
                "exec_command" => (
                    &[
                        "cmd",
                        "justification",
                        "login",
                        "max_output_tokens",
                        "prefix_rule",
                        "sandbox_permissions",
                        "shell",
                        "tty",
                        "workdir",
                        "yield_time_ms",
                    ],
                    &["cmd"],
                    &["max_output_tokens", "yield_time_ms"],
                ),
                "write_stdin" => (
                    &["chars", "max_output_tokens", "session_id", "yield_time_ms"],
                    &["session_id"],
                    &["max_output_tokens", "session_id", "yield_time_ms"],
                ),
                _ => continue,
            };
        let mut matching = tools
            .iter()
            .filter(|tool| tool.get("name").and_then(Value::as_str) == Some(name));
        let Some(tool) = matching.next() else {
            continue;
        };
        if matching.next().is_some() {
            continue;
        }
        let Some(schema) = tool.as_object() else {
            continue;
        };
        if !is_registered_codex_tool_schema(schema, property_names, required_names) {
            continue;
        }
        let Some(arguments_text) = item.get("arguments").and_then(Value::as_str) else {
            continue;
        };
        let Some(mut arguments) = parse_resp03_unambiguous_object(arguments_text) else {
            continue;
        };
        let Some(arguments_object) = arguments.as_object_mut() else {
            continue;
        };
        if arguments_object.iter().any(|(field, value)| {
            if table_fsm::select(integer_fields, |&key| key == field).is_some() {
                match value {
                    Value::Number(_) => safe_unsigned_integer(value).is_none(),
                    Value::Object(_) | Value::Array(_) => true,
                    _ => false,
                }
            } else {
                match value {
                    Value::Number(_) | Value::Object(_) => true,
                    Value::Array(items) => !items.iter().all(Value::is_string),
                    _ => false,
                }
            }
        }) {
            continue;
        }
        let mut changed = false;
        for field in integer_fields {
            if tool
                .pointer(&format!("/parameters/properties/{field}/type"))
                .and_then(Value::as_str)
                != Some("integer")
            {
                continue;
            }
            let Some(value) = arguments_object.get_mut(*field) else {
                continue;
            };
            let Some(number) = value.as_number().filter(|number| number.is_f64()) else {
                continue;
            };
            if let Some(integer) = safe_unsigned_integer(&Value::Number(number.clone())) {
                *value = Value::from(integer);
                changed = true;
            }
        }
        if changed {
            if let Ok(encoded) = serde_json::to_string(&arguments) {
                item["arguments"] = Value::String(encoded);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn registered_exec_command_tool() -> Value {
        json!({
            "type": "function",
            "strict": false,
            "name": "exec_command",
            "description": "Runs a command in a PTY, returning output or a session ID.",
            "parameters": {
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "cmd": {"type": "string"},
                    "justification": {"type": "string"},
                    "login": {"type": "boolean"},
                    "max_output_tokens": {"type": "integer"},
                    "prefix_rule": {"type": "array", "items": {"type": "string"}},
                    "sandbox_permissions": {"type": "string", "enum": ["read-only", "workspace-write"]},
                    "shell": {"type": "string"},
                    "tty": {"type": "boolean"},
                    "workdir": {"type": "string"},
                    "yield_time_ms": {"type": "integer"}
                },
                "required": ["cmd"]
            }
        })
    }

    #[test]
    fn restores_integral_floats_to_declared_integer_fields() {
        let request = json!({"tools": [registered_exec_command_tool()]});
        let mut response = json!({
            "status": "completed",
            "output": [{
                "type": "function_call",
                "call_id": "call_1",
                "name": "exec_command",
                "arguments": json!({"cmd": "ls", "max_output_tokens": 1024.0, "yield_time_ms": 500.0}).to_string()
            }]
        });
        normalize_codex_integer_tool_values_at_resp03(&request, &mut response);
        let arguments: Value =
            serde_json::from_str(response["output"][0]["arguments"].as_str().unwrap()).unwrap();
        assert_eq!(arguments["max_output_tokens"], json!(1024));
        assert_eq!(arguments["yield_time_ms"], json!(500));
        assert_eq!(arguments["cmd"], json!("ls"));
    }

    #[test]
    fn leaves_ambiguous_or_unsafe_arguments_opaque() {
        let request = json!({"tools": [registered_exec_command_tool()]});
        // Non-integer scalar inside an integer field must not be rewritten.
        let mut response = json!({
            "output": [{
                "type": "function_call",
                "name": "exec_command",
                "arguments": json!({"cmd": "ls", "max_output_tokens": 12.5}).to_string()
            }]
        });
        normalize_codex_integer_tool_values_at_resp03(&request, &mut response);
        assert!(response["output"][0]["arguments"]
            .as_str()
            .unwrap()
            .contains("12.5"));

        // Nested object in a scalar field aborts the whole call.
        let mut response = json!({
            "output": [{
                "type": "function_call",
                "name": "exec_command",
                "arguments": json!({"cmd": {"nested": true}, "max_output_tokens": 4.0}).to_string()
            }]
        });
        normalize_codex_integer_tool_values_at_resp03(&request, &mut response);
        assert!(response["output"][0]["arguments"]
            .as_str()
            .unwrap()
            .contains("nested"));
    }

    #[test]
    fn ignores_unregistered_tool_names() {
        let request = json!({"tools": [json!({"type": "function", "name": "other_tool"})]});
        let mut response = json!({
            "output": [{
                "type": "function_call",
                "name": "other_tool",
                "arguments": "{\"limit\": 7.0}"
            }]
        });
        normalize_codex_integer_tool_values_at_resp03(&request, &mut response);
        assert_eq!(
            response["output"][0]["arguments"],
            json!("{\"limit\": 7.0}")
        );
    }
}
