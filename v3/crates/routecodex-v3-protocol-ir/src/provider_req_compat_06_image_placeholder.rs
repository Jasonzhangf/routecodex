//! Default-text provider compat image placeholder projection.
//!
//! Only protocol content fields in the selected attempt's wire body are
//! visited. Image parts and inline data-URL references become the canonical
//! text placeholder when the selected target cannot accept vision input.

use crate::provider_req_compat_06_content_layout::protocol_content_layout;
use routecodex_v3_config::table_fsm::contains_key;
use serde_json::{json, Value};

pub const IMAGE_PLACEHOLDER: &str = "[Image]";

const IMAGE_PLACEHOLDER_TOOL_OUTPUT_TYPES: &[(&str, bool)] = &[
    ("function_call_output", true),
    ("custom_tool_call_output", true),
];

pub fn is_inline_image_reference(text: &str) -> bool {
    let trimmed = text.trim();
    trimmed.starts_with("data:image/") && !trimmed.chars().any(char::is_whitespace)
}

pub fn project_image_part(part: &mut Value, text_type: &str) -> bool {
    let Some(part) = part.as_object_mut() else {
        return false;
    };
    let is_image = match part.get("type").and_then(Value::as_str) {
        Some("input_image" | "output_image" | "image_url" | "image") => true,
        None => {
            part.contains_key("image_url")
                || part
                    .get("data")
                    .and_then(Value::as_str)
                    .is_some_and(|data| data.starts_with("data:image/"))
        }
        _ => false,
    };
    if !is_image {
        return false;
    }
    for field in [
        "image_url",
        "file_url",
        "file_id",
        "source",
        "data",
        "media_type",
        "detail",
        "url",
    ] {
        part.remove(field);
    }
    part.insert("type".into(), json!(text_type));
    part.insert("text".into(), json!(IMAGE_PLACEHOLDER));
    true
}

/// Only visit protocol content fields in the selected attempt's wire body.
pub fn project_default_text_attempt_images(payload: &mut Value, protocol: &str) {
    let layout = protocol_content_layout(protocol);
    let Some(messages) = payload
        .get_mut(layout.messages_field)
        .and_then(Value::as_array_mut)
    else {
        return;
    };
    for message in messages {
        let text_type = if message["role"] == "assistant" {
            layout.assistant_text_type
        } else {
            layout.default_text_type
        };
        if message["type"].as_str().is_some_and(|message_type| {
            contains_key(IMAGE_PLACEHOLDER_TOOL_OUTPUT_TYPES, message_type)
        }) && protocol == "responses"
        {
            if let Some(output) = message.get_mut("output") {
                project_tool_output(output, text_type);
            }
        }
        if protocol == "openai_chat" && message["role"] == "tool" {
            if let Some(output) = message.get_mut(layout.parts_field) {
                project_tool_output(output, text_type);
            }
            continue;
        }
        if let Some(parts) = message
            .get_mut(layout.parts_field)
            .and_then(Value::as_array_mut)
        {
            if protocol == "gemini" {
                project_gemini_parts(parts);
                continue;
            }
            for part in parts {
                if protocol == "anthropic" && part["type"] == "tool_result" {
                    if let Some(output) = part.get_mut("content") {
                        project_tool_output(output, text_type);
                    }
                } else {
                    project_image_part(part, text_type);
                }
            }
        }
    }
}

fn project_tool_output(output: &mut Value, text_type: &str) {
    project_tool_output_parts(output, |part| project_image_part(part, text_type));
}

fn project_tool_output_parts(output: &mut Value, mut project: impl FnMut(&mut Value) -> bool) {
    if let Some(parts) = output.as_array_mut() {
        for part in parts {
            project(part);
        }
    } else if let Some(text) = output.as_str() {
        if is_inline_image_reference(text) {
            *output = json!(IMAGE_PLACEHOLDER);
            return;
        }
        // Responses may carry the tool's content-part array as JSON text.
        if let Ok(mut parts) = serde_json::from_str::<Vec<Value>>(text) {
            let mut changed = false;
            for part in &mut parts {
                changed |= project(part);
            }
            if changed {
                *output = Value::String(Value::Array(parts).to_string());
            }
        }
    }
}

fn project_gemini_parts(parts: &mut Vec<Value>) {
    for mut part in std::mem::take(parts) {
        let mut placeholders = Vec::new();
        if let Some(tool) = part.get_mut("functionResponse") {
            if let Some(output) = tool
                .get_mut("response")
                .and_then(|response| response.get_mut("output"))
            {
                project_tool_output_parts(output, |part| {
                    project_gemini_image_part(part) || project_image_part(part, "text")
                });
            }
            if let Some(attachments) = tool.get_mut("parts").and_then(Value::as_array_mut) {
                attachments.retain_mut(|attachment| {
                    if project_gemini_image_part(attachment) {
                        placeholders.push(std::mem::take(attachment));
                        false
                    } else {
                        true
                    }
                });
            }
        } else {
            project_gemini_image_part(&mut part);
        }
        // FunctionResponsePart is an attachment. Put text placeholders next to
        // the function response as ordinary Gemini Parts.
        parts.push(part);
        parts.extend(placeholders);
    }
}

fn project_gemini_image_part(part: &mut Value) -> bool {
    for field in ["inlineData", "inline_data", "fileData", "file_data"] {
        if part[field]
            .get("mimeType")
            .or_else(|| part[field].get("mime_type"))
            .and_then(Value::as_str)
            .is_some_and(|mime| mime.starts_with("image/"))
        {
            if let Some(part) = part.as_object_mut() {
                part.remove(field);
                part.insert("text".into(), json!(IMAGE_PLACEHOLDER));
                return true;
            }
            break;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inline_image_reference_requires_data_image_prefix_without_whitespace() {
        assert!(is_inline_image_reference(" data:image/png;base64,AAAA "));
        assert!(!is_inline_image_reference("data:image/png;base64,AA AA"));
        assert!(!is_inline_image_reference(
            "https://example.invalid/image.png"
        ));
    }

    #[test]
    fn project_image_part_replaces_known_image_shapes_with_text_placeholder() {
        for mut part in [
            json!({"type": "input_image", "image_url": "data:image/png;base64,AAAA", "detail": "high"}),
            json!({"type": "image_url", "image_url": {"url": "https://example.invalid/image.png"}}),
            json!({"image_url": "https://example.invalid/image.png"}),
            json!({"type": "image", "data": "data:image/png;base64,AAAA", "media_type": "image/png"}),
        ] {
            assert!(project_image_part(&mut part, "input_text"));
            assert_eq!(part, json!({"type": "input_text", "text": "[Image]"}));
        }
        let mut text = json!({"type": "text", "text": "hello"});
        assert!(!project_image_part(&mut text, "input_text"));
        assert_eq!(text, json!({"type": "text", "text": "hello"}));
    }

    #[test]
    fn responses_projects_message_parts_and_tool_outputs() {
        let mut payload = json!({
            "input": [
                {
                    "role": "user",
                    "content": [
                        {"type": "input_text", "text": "keep"},
                        {"type": "input_image", "image_url": "data:image/png;base64,AAAA"}
                    ]
                },
                {
                    "role": "assistant",
                    "content": [
                        {"type": "image_url", "image_url": {"url": "https://example.invalid/a.png"}}
                    ]
                },
                {
                    "type": "function_call_output",
                    "output": [
                        {"type": "input_image", "image_url": "https://example.invalid/b.png"}
                    ]
                },
                {
                    "type": "custom_tool_call_output",
                    "output": "[{\"type\":\"input_image\",\"image_url\":\"https://example.invalid/c.png\"}]"
                }
            ]
        });
        project_default_text_attempt_images(&mut payload, "responses");
        assert_eq!(
            payload["input"][0]["content"][0],
            json!({"type": "input_text", "text": "keep"})
        );
        assert_eq!(
            payload["input"][0]["content"][1],
            json!({"type": "input_text", "text": "[Image]"})
        );
        assert_eq!(
            payload["input"][1]["content"][0],
            json!({"type": "output_text", "text": "[Image]"})
        );
        assert_eq!(
            payload["input"][2]["output"][0],
            json!({"type": "input_text", "text": "[Image]"})
        );
        assert_eq!(
            payload["input"][3]["output"],
            json!("[{\"text\":\"[Image]\",\"type\":\"input_text\"}]")
        );
    }

    #[test]
    fn openai_chat_projects_tool_role_string_and_parts() {
        let mut payload = json!({
            "messages": [
                {
                    "role": "user",
                    "content": [
                        {"type": "image_url", "image_url": {"url": "https://example.invalid/a.png"}}
                    ]
                },
                {
                    "role": "assistant",
                    "content": [{"type": "image", "data": "data:image/png;base64,AAAA"}]
                },
                {
                    "role": "tool",
                    "content": "data:image/png;base64,AAAA"
                },
                {
                    "role": "tool",
                    "content": [{"type": "image_url", "image_url": {"url": "https://example.invalid/b.png"}}]
                }
            ]
        });
        project_default_text_attempt_images(&mut payload, "openai_chat");
        assert_eq!(
            payload["messages"][0]["content"][0],
            json!({"type": "text", "text": "[Image]"})
        );
        assert_eq!(
            payload["messages"][1]["content"][0],
            json!({"type": "text", "text": "[Image]"})
        );
        assert_eq!(payload["messages"][2]["content"], json!("[Image]"));
        assert_eq!(
            payload["messages"][3]["content"][0],
            json!({"type": "text", "text": "[Image]"})
        );
    }

    #[test]
    fn anthropic_projects_tool_result_content_and_preserves_text_blocks() {
        let mut payload = json!({
            "messages": [
                {
                    "role": "user",
                    "content": [
                        {"type": "text", "text": "keep"},
                        {"type": "image", "source": {"type": "base64", "data": "AAAA"}},
                        {
                            "type": "tool_result",
                            "content": [
                                {"type": "image", "source": {"type": "base64", "data": "AAAA"}}
                            ]
                        }
                    ]
                }
            ]
        });
        project_default_text_attempt_images(&mut payload, "anthropic");
        assert_eq!(
            payload["messages"][0]["content"][0],
            json!({"type": "text", "text": "keep"})
        );
        assert_eq!(
            payload["messages"][0]["content"][1],
            json!({"type": "text", "text": "[Image]"})
        );
        assert_eq!(
            payload["messages"][0]["content"][2]["content"][0],
            json!({"type": "text", "text": "[Image]"})
        );
    }

    #[test]
    fn gemini_projects_inline_and_file_parts_and_function_response_attachments() {
        let mut payload = json!({
            "contents": [
                {
                    "role": "user",
                    "parts": [
                        {"inlineData": {"mimeType": "image/png", "data": "AAAA"}},
                        {"file_data": {"mime_type": "image/jpeg", "file_uri": "gs://x/y"}},
                        {"text": "keep"}
                    ]
                },
                {
                    "role": "tool",
                    "parts": [
                        {
                            "functionResponse": {
                                "name": "fn",
                                "response": {
                                    "output": [
                                        {"type": "image", "source": {"type": "base64", "data": "AAAA"}}
                                    ]
                                },
                                "parts": [
                                    {"inline_data": {"mime_type": "image/png", "data": "AAAA"}},
                                    {"text": "keep"}
                                ]
                            }
                        }
                    ]
                }
            ]
        });
        project_default_text_attempt_images(&mut payload, "gemini");
        assert_eq!(
            payload["contents"][0]["parts"],
            json!([
                {"text": "[Image]"},
                {"text": "[Image]"},
                {"text": "keep"}
            ])
        );
        assert_eq!(
            payload["contents"][1]["parts"],
            json!([
                {
                    "functionResponse": {
                        "name": "fn",
                        "response": {"output": [{"type": "text", "text": "[Image]"}]},
                        "parts": [{"text": "keep"}]
                    }
                },
                {"text": "[Image]"}
            ])
        );
    }
}
