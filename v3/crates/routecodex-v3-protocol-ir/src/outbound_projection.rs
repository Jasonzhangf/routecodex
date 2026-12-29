//! Shared outbound projection primitives used by protocol IR converters.

use serde_json::{Map, Value};

/// One target-protocol omission produced by outbound projection.
#[derive(Debug, Clone, PartialEq)]
pub struct OutboundProjectionDrop {
    pub target_protocol: String,
    pub json_path: String,
    pub reason: String,
    pub canonical_value: Value,
    pub drop_site: String,
}

impl OutboundProjectionDrop {
    pub fn new(
        target_protocol: impl Into<String>,
        json_path: impl Into<String>,
        reason: impl Into<String>,
        canonical_value: Value,
        drop_site: impl Into<String>,
    ) -> Self {
        Self {
            target_protocol: target_protocol.into(),
            json_path: json_path.into(),
            reason: reason.into(),
            canonical_value,
            drop_site: drop_site.into(),
        }
    }
}

const SYSTEM_INSTRUCTION_ROLES: &[(&str, bool)] = &[("system", true), ("developer", true)];
const NON_ASSISTANT_ROLES: &[(&str, bool)] =
    &[("user", true), ("system", true), ("developer", true)];
const TOOL_RESULT_ROLES: &[(&str, bool)] = &[("tool", true)];
const CHAT_ROLE_WIRE_ALIASES: &[(&str, &str)] = &[("developer", "system")];
const RETAINED_TOOL_RESULT_PART_TYPES: &[(&str, bool)] = &[("image_url", true), ("file", true)];

const UNMAPPED_OPENAI_SEARCH_KINDS: &[(&str, bool)] = &[
    ("web_search", true),
    ("web_search_preview", true),
    ("web_search_preview_2025_03_11", true),
];
const REQUIRED_TOOL_CHOICE_KINDS: &[(&str, bool)] = &[("required", true)];

pub(crate) fn enabled_key(rows: &[(&str, bool)], key: &str) -> bool {
    rows.iter().any(|&(row, enabled)| enabled && row == key)
}

pub fn is_unmapped_openai_search_kind(kind: Option<&str>) -> bool {
    kind.is_some_and(|kind| enabled_key(UNMAPPED_OPENAI_SEARCH_KINDS, kind))
}

pub fn is_required_tool_choice_kind(kind: Option<&str>) -> bool {
    kind.is_some_and(|kind| enabled_key(REQUIRED_TOOL_CHOICE_KINDS, kind))
}

const HOSTED_TOOL_SEARCH_KINDS: &[(&str, bool)] = &[("tool_search", true)];
const CUSTOM_TOOL_RETAINED_FIELDS: &[(&str, bool)] = &[
    ("type", true),
    ("name", true),
    ("description", true),
    ("format", true),
];
const TOOL_SEARCH_RETAINED_FIELDS: &[(&str, bool)] = &[
    ("type", true),
    ("execution", true),
    ("description", true),
    ("parameters", true),
];
const FUNCTION_TOOL_RETAINED_FIELDS: &[(&str, bool)] = &[
    ("name", true),
    ("description", true),
    ("parameters", true),
    ("strict", true),
];
const CHAT_PROVIDER_TOOL_KIND_CLASSES: &[(&str, ChatProviderToolKindClass)] = &[
    ("function", ChatProviderToolKindClass::Function),
    ("tool_search", ChatProviderToolKindClass::ToolSearch),
    ("custom", ChatProviderToolKindClass::Custom),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChatProviderToolKindClass {
    Function,
    ToolSearch,
    Custom,
    Unmapped,
}

pub fn is_hosted_tool_search_kind(kind: Option<&str>) -> bool {
    kind.is_some_and(|kind| enabled_key(HOSTED_TOOL_SEARCH_KINDS, kind))
}

pub fn classify_chat_provider_tool_kind(kind: Option<&str>) -> ChatProviderToolKindClass {
    let Some(kind) = kind else {
        return ChatProviderToolKindClass::Unmapped;
    };
    CHAT_PROVIDER_TOOL_KIND_CLASSES
        .iter()
        .find_map(|&(candidate, class)| (candidate == kind).then_some(class))
        .unwrap_or(ChatProviderToolKindClass::Unmapped)
}

pub fn is_retained_custom_tool_field(field: &str) -> bool {
    enabled_key(CUSTOM_TOOL_RETAINED_FIELDS, field)
}

pub fn is_retained_tool_search_field(field: &str) -> bool {
    enabled_key(TOOL_SEARCH_RETAINED_FIELDS, field)
}

pub fn function_tool_retained_fields() -> &'static [(&'static str, bool)] {
    FUNCTION_TOOL_RETAINED_FIELDS
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResponsesTextFormatClass {
    Text,
    JsonObject,
    JsonSchema,
    Unsupported,
}

const RESPONSES_TEXT_FORMAT_CLASSES: &[(&str, ResponsesTextFormatClass)] = &[
    ("text", ResponsesTextFormatClass::Text),
    ("json_object", ResponsesTextFormatClass::JsonObject),
    ("json_schema", ResponsesTextFormatClass::JsonSchema),
];

pub fn classify_responses_text_format(format_type: &str) -> ResponsesTextFormatClass {
    RESPONSES_TEXT_FORMAT_CLASSES
        .iter()
        .find_map(|&(candidate, class)| (candidate == format_type).then_some(class))
        .unwrap_or(ResponsesTextFormatClass::Unsupported)
}

pub fn is_system_instruction_role(role: &str) -> bool {
    enabled_key(SYSTEM_INSTRUCTION_ROLES, role)
}

pub fn is_non_assistant_role(role: &str) -> bool {
    enabled_key(NON_ASSISTANT_ROLES, role)
}

pub fn is_tool_result_role(role: &str) -> bool {
    enabled_key(TOOL_RESULT_ROLES, role)
}

pub fn role_wire_alias(role: &str) -> Option<&'static str> {
    CHAT_ROLE_WIRE_ALIASES
        .iter()
        .find_map(|&(candidate, alias)| (candidate == role).then_some(alias))
}

pub fn is_retained_tool_result_part_type(part_type: &str) -> bool {
    enabled_key(RETAINED_TOOL_RESULT_PART_TYPES, part_type)
}

pub fn json_path_child(parent: &str, key: &str) -> String {
    if !key.is_empty()
        && key
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
    {
        format!("{parent}.{key}")
    } else {
        format!(
            "{parent}[{}]",
            serde_json::to_string(key).unwrap_or_else(|_| "\"?\"".to_string())
        )
    }
}

pub fn provider_function_name(name: &str) -> String {
    name.to_owned()
}

/// Format a tool call id as a Responses function-call item id while retaining
/// a collision-resistant hash suffix whenever the raw value is normalized.
pub fn compact_tool_id(prefix: &str, raw: &str) -> String {
    const MAX_ID_LEN: usize = 64;
    let trimmed = raw.trim();
    let (stripped, stripped_source_prefix) = if let Some(value) = trimmed.strip_prefix("functions.")
    {
        (value, true)
    } else if let Some(value) = trimmed.strip_prefix("call_") {
        (value, true)
    } else if let Some(value) = trimmed.strip_prefix("fc_") {
        (value, true)
    } else {
        (trimmed, false)
    };
    let safe_full: String = stripped
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric() || *ch == '_' || *ch == '-')
        .collect();
    let lossless = !stripped_source_prefix
        && !safe_full.is_empty()
        && safe_full == stripped
        && prefix.len() + safe_full.len() <= MAX_ID_LEN;
    if lossless {
        return format!("{prefix}{safe_full}");
    }
    let hash = compact_tool_id_hash(raw);
    if safe_full.is_empty() {
        format!("{prefix}{hash}")
    } else {
        format!("{prefix}{safe_full}_{hash}")
    }
}

fn compact_tool_id_hash(raw: &str) -> String {
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in raw.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{hash:016x}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compact_tool_id_normalizes_prefixes_and_preserves_hashes() {
        let mut hash: u64 = 0xcbf29ce484222325;
        for byte in "call_abc".as_bytes() {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(0x100000001b3);
        }
        assert_eq!(
            compact_tool_id("fc_", "call_abc"),
            format!("fc_abc_{hash:016x}")
        );
        assert_eq!(compact_tool_id("fc_", "already_safe"), "fc_already_safe");
        let long = "x".repeat(80);
        assert_eq!(
            compact_tool_id("fc_", &long),
            format!("fc_{long}_{}", compact_tool_id_hash(&long))
        );
        assert_eq!(
            compact_tool_id("fc_", ""),
            format!("fc_{}", compact_tool_id_hash(""))
        );
        assert_ne!(
            compact_tool_id("fc_", "call_a"),
            compact_tool_id("fc_", "functions.a")
        );
    }
}

pub fn is_native_anthropic_search_tool(tool_type: Option<&str>) -> bool {
    tool_type
        .and_then(|kind| kind.strip_prefix("web_search_"))
        .is_some_and(|version| version.len() == 8 && version.bytes().all(|b| b.is_ascii_digit()))
}

fn is_unmapped_openai_search_type(kind: Option<&str>) -> bool {
    is_unmapped_openai_search_kind(kind)
}

pub fn omit_incompatible_native_search_declarations(
    payload: &mut Value,
    protocol: &str,
    drops: &mut Vec<OutboundProjectionDrop>,
) {
    let Some(root) = payload.as_object_mut() else {
        return;
    };
    let is_unmappable_type = |kind: Option<&str>| {
        is_native_anthropic_search_tool(kind)
            || (protocol == "gemini" && is_unmapped_openai_search_type(kind))
    };
    let choice = root.get("tool_choice");
    let requires_tool = choice.is_some_and(|choice| {
        let kind = choice
            .get("type")
            .and_then(Value::as_str)
            .or_else(|| choice.as_str());
        is_required_tool_choice_kind(kind)
    });
    let chooses_native_search = choice.is_some_and(|choice| {
        let kind = choice
            .get("type")
            .and_then(Value::as_str)
            .or_else(|| choice.as_str());
        is_unmappable_type(kind)
    });
    let forced_name = choice
        .and_then(|choice| {
            choice
                .get("name")
                .or_else(|| choice.pointer("/function/name"))
        })
        .and_then(Value::as_str)
        .map(str::to_owned);
    let Some(tools) = root.get_mut("tools").and_then(Value::as_array_mut) else {
        return;
    };
    let mut omitted_any = false;
    let mut omitted_forced_tool = false;
    let mut retained_forced_tool = false;
    let mut index = 0;
    tools.retain(|tool| {
        let path_index = index;
        index += 1;
        let name = tool
            .get("name")
            .or_else(|| tool.pointer("/function/name"))
            .and_then(Value::as_str);
        let is_forced = name.is_some() && name == forced_name.as_deref();
        if !is_unmappable_type(tool.get("type").and_then(Value::as_str)) {
            retained_forced_tool |= is_forced;
            return true;
        }
        omitted_any = true;
        omitted_forced_tool |= is_forced;
        drops.push(OutboundProjectionDrop::new(
            protocol,
            format!("$.tools[{path_index}]"),
            "unmapped_target_protocol_field_unrepresentable",
            tool.clone(),
            "omit_incompatible_native_search_declarations",
        ));
        false
    });
    if !omitted_any {
        return;
    }
    let only_omitted_tools = tools.is_empty();
    let orphaned_choice = chooses_native_search
        || (only_omitted_tools && requires_tool)
        || (omitted_forced_tool && !retained_forced_tool);
    if orphaned_choice {
        let choice = root
            .remove("tool_choice")
            .expect("matched choice must exist");
        drops.push(OutboundProjectionDrop::new(
            protocol,
            "$.tool_choice",
            "unmapped_target_protocol_field_unrepresentable",
            choice,
            "omit_incompatible_native_search_declarations",
        ));
    }
    if only_omitted_tools {
        root.remove("tools");
    }
}

const OPENAI_CHAT_TEXT_PART_ALIASES: &[(&str, bool)] = &[
    ("input_text", true),
    ("output_text", true),
    ("commentary", true),
];
const OPENAI_CHAT_IMAGE_PART_ALIASES: &[(&str, bool)] = &[("input_image", true)];

pub fn normalize_openai_chat_message_content_part(part: &Value) -> Result<Value, String> {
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
    if enabled_key(OPENAI_CHAT_TEXT_PART_ALIASES, part_type.as_str()) {
        row.insert("type".to_string(), Value::String("text".to_string()));
    } else if enabled_key(OPENAI_CHAT_IMAGE_PART_ALIASES, part_type.as_str()) {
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

pub fn unrepresentable_call_extension_paths(source: &Value, target_protocol: &str) -> Vec<String> {
    if !matches!(target_protocol, "openai_chat" | "anthropic") {
        return Vec::new();
    }
    let mut paths = Vec::new();
    for (message_index, message) in source
        .get("messages")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .enumerate()
    {
        for (call_index, call) in message
            .get("tool_calls")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .enumerate()
        {
            if call.get("thought_signature").is_some() {
                paths.push(format!(
                    "$.messages[{message_index}].tool_calls[{call_index}].thought_signature"
                ));
            }
        }
    }
    paths
}
