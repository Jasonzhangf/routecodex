//! Shared outbound projection primitives used by protocol IR converters.

use serde_json::Value;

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

const UNMAPPED_OPENAI_SEARCH_KINDS: &[(&str, bool)] = &[
    ("web_search", true),
    ("web_search_preview", true),
    ("web_search_preview_2025_03_11", true),
];
const REQUIRED_TOOL_CHOICE_KINDS: &[(&str, bool)] = &[("required", true)];

fn enabled_key(rows: &[(&str, bool)], key: &str) -> bool {
    rows.iter().any(|&(row, enabled)| enabled && row == key)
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

pub fn is_native_anthropic_search_tool(tool_type: Option<&str>) -> bool {
    tool_type
        .and_then(|kind| kind.strip_prefix("web_search_"))
        .is_some_and(|version| version.len() == 8 && version.bytes().all(|b| b.is_ascii_digit()))
}

fn is_unmapped_openai_search_type(kind: Option<&str>) -> bool {
    kind.is_some_and(|kind| enabled_key(UNMAPPED_OPENAI_SEARCH_KINDS, kind))
}

fn is_required_tool_choice_kind(kind: Option<&str>) -> bool {
    kind.is_some_and(|kind| enabled_key(REQUIRED_TOOL_CHOICE_KINDS, kind))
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
