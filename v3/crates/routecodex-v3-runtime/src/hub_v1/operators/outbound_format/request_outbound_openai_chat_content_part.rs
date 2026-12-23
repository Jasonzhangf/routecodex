use serde_json::{Map, Value};

// @table:decisions object=OpenAiChatTextPartAliases module=outbound-format
const OPENAI_CHAT_TEXT_PART_ALIASES: &[(&str, bool)] = &[
    ("input_text", true),
    ("output_text", true),
    ("commentary", true),
];
// @table:decisions object=OpenAiChatImagePartAliases module=outbound-format
const OPENAI_CHAT_IMAGE_PART_ALIASES: &[(&str, bool)] = &[("input_image", true)];

pub(super) fn normalize_openai_chat_message_content_part(part: &Value) -> Result<Value, String> {
    let mut normalized = part.clone();
    let Some(row) = normalized.as_object_mut() else {
        return Ok(normalized);
    };
    let part_type = row
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    if routecodex_v3_config::table_fsm::contains_key(
        OPENAI_CHAT_TEXT_PART_ALIASES,
        part_type.as_str(),
    ) {
        row.insert("type".to_string(), Value::String("text".to_string()));
    } else if routecodex_v3_config::table_fsm::contains_key(
        OPENAI_CHAT_IMAGE_PART_ALIASES,
        part_type.as_str(),
    ) {
        row.insert("type".to_string(), Value::String("image_url".to_string()));
        let image_url_value = match row.get("image_url").cloned() {
            Some(Value::String(url)) => Some(Value::Object(Map::from_iter([(
                "url".to_string(),
                Value::String(url),
            )]))),
            Some(Value::Object(existing)) => Some(Value::Object(existing)),
            _ => None,
        };
        if let Some(image_url) = image_url_value {
            row.insert("image_url".to_string(), image_url);
        }
    }
    Ok(normalized)
}
