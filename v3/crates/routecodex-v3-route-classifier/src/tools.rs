use routecodex_v3_fsm::{ordered, select};
use serde_json::Value;

use crate::shell::classify_shell_command;

// @table:decisions object=ThinkingToolExactNames module=route-classifier
const THINKING_TOOL_EXACT: &[(&str, bool)] = &[
    ("analyze_code", true),
    ("analyze_document", true),
    ("compare_files", true),
    ("inspect_file", true),
    ("review_code", true),
    ("request_user_input", true),
    ("update_plan", true),
    ("read", true),
    ("read_file", true),
    ("read_text", true),
    ("read_text_file", true),
    ("read_document", true),
    ("view_file", true),
    ("view_code", true),
    ("view_document", true),
    ("view_image", true),
    ("open_file", true),
    ("get_file", true),
    ("describe_current_request", true),
];
// @table:decisions object=WriteToolExactNames module=route-classifier
const WRITE_TOOL_EXACT: &[(&str, bool)] = &[
    ("edit", true),
    ("write", true),
    ("multiedit", true),
    ("apply_patch", true),
    ("write_file", true),
    ("create_file", true),
    ("modify_file", true),
    ("edit_file", true),
    ("update_file", true),
    ("save_file", true),
    ("append_file", true),
    ("replace_file", true),
];
// @table:decisions object=SearchToolExactNames module=route-classifier
const SEARCH_TOOL_EXACT: &[(&str, bool)] = &[
    ("list", true),
    ("search_files", true),
    ("find_files", true),
    ("search_documents", true),
    ("search_repo", true),
    ("glob_search", true),
    ("grep_files", true),
    ("code_search", true),
    ("lookup_symbol", true),
    ("list_files", true),
    ("list_directory", true),
    ("list_dir", true),
];
// @table:decisions object=SearchToolKeywords module=route-classifier
const SEARCH_TOOL_KEYWORDS: &[(&str, bool)] = &[
    ("find", true),
    ("grep", true),
    ("glob", true),
    ("lookup", true),
    ("locate", true),
];
// @table:decisions object=WebToolKeywords module=route-classifier
const WEB_TOOL_KEYWORDS: &[(&str, bool)] = &[
    ("websearch", true),
    ("web_search", true),
    ("web-search", true),
    ("webfetch", true),
    ("web_fetch", true),
    ("web_request", true),
    ("search_web", true),
    ("internet_search", true),
];
// @table:decisions object=SearchToolPrefixes module=route-classifier
const SEARCH_TOOL_PREFIXES: &[(&str, bool)] = &[("list_", true), ("list-", true)];
// @table:decisions object=ShellToolNames module=route-classifier
const SHELL_TOOL_NAMES: &[(&str, bool)] = &[
    ("shell_command", true),
    ("shell", true),
    ("bash", true),
    ("exec_command", true),
];
// @table:decisions object=ShellThinkingCommands module=route-classifier
pub(crate) const SHELL_THINKING_COMMANDS: &[(&str, bool)] = &[
    ("cat", true),
    ("head", true),
    ("tail", true),
    ("strings", true),
    ("less", true),
    ("more", true),
    ("nl", true),
];
// @table:decisions object=ShellSearchCommands module=route-classifier
pub(crate) const SHELL_SEARCH_COMMANDS: &[(&str, bool)] = &[
    ("rg", true),
    ("ripgrep", true),
    ("grep", true),
    ("egrep", true),
    ("fgrep", true),
    ("ag", true),
    ("ack", true),
    ("find", true),
    ("fd", true),
    ("locate", true),
    ("codesearch", true),
    ("ls", true),
    ("tree", true),
    ("pwd", true),
];
// @table:decisions object=ShellWriteCommands module=route-classifier
pub(crate) const SHELL_WRITE_COMMANDS: &[(&str, bool)] = &[
    ("apply_patch", true),
    ("tee", true),
    ("touch", true),
    ("truncate", true),
    ("patch", true),
    ("cp", true),
    ("mv", true),
    ("rm", true),
    ("mkdir", true),
    ("rmdir", true),
    ("ln", true),
    ("chmod", true),
    ("chown", true),
];
// @table:decisions object=CommandTextCandidateFields module=route-classifier
const COMMAND_TEXT_CANDIDATE_FIELDS: &[(&str, bool)] = &[
    ("command", true),
    ("cmd", true),
    ("input", true),
    ("code", true),
    ("script", true),
    ("text", true),
    ("prompt", true),
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RouteToolCallClassification {
    pub category: String,
    pub name: String,
    pub snippet: Option<String>,
}

pub fn classify_tool_call(
    raw_name: &str,
    raw_arguments: Option<&Value>,
) -> Option<RouteToolCallClassification> {
    let raw_name = raw_name.trim();
    if raw_name.is_empty() || !looks_like_valid_tool_name_for_routing(raw_name) {
        return None;
    }
    let function_name = canonicalize_tool_name(raw_name).to_lowercase();
    if should_skip_malformed_tool_call_for_routing(function_name.as_str(), raw_arguments) {
        return None;
    }
    let args = parse_tool_arguments(raw_arguments);
    let command_text = extract_command_text(args.as_ref());
    let shell_category = select(SHELL_TOOL_NAMES, |(item, _)| *item == function_name)
        .map(|_| classify_shell_command(&command_text));
    let category = categorize_tool_name(&function_name, shell_category.as_deref()).to_owned();
    Some(RouteToolCallClassification {
        category,
        name: function_name,
        snippet: build_command_snippet(&command_text),
    })
}

fn looks_like_valid_tool_name_for_routing(raw_name: &str) -> bool {
    let trimmed = raw_name.trim();
    if trimmed.is_empty() {
        return false;
    }
    !trimmed.chars().any(|ch| {
        ch.is_whitespace()
            || matches!(
                ch,
                '"' | '\'' | '`' | '|' | '&' | ';' | '<' | '>' | '(' | ')' | '{' | '}' | '[' | ']'
            )
    })
}

fn should_skip_malformed_tool_call_for_routing(
    function_name: &str,
    raw_arguments: Option<&Value>,
) -> bool {
    let normalized = function_name.trim().to_lowercase();
    if normalized.is_empty() {
        return true;
    }
    if normalized == "apply_patch" {
        return !looks_like_valid_apply_patch_arguments_for_routing(raw_arguments);
    }
    if normalized == "write_stdin" {
        return !looks_like_valid_write_stdin_arguments_for_routing(raw_arguments);
    }
    if select(SHELL_TOOL_NAMES, |(item, _)| *item == normalized).is_some() {
        return !looks_like_valid_shell_like_arguments_for_routing(raw_arguments);
    }
    false
}

fn looks_like_valid_apply_patch_arguments_for_routing(raw_arguments: Option<&Value>) -> bool {
    let Some(value) = raw_arguments else {
        return false;
    };
    match value {
        Value::String(text) => {
            let trimmed = text.trim();
            if trimmed.is_empty() {
                return false;
            }
            if let Ok(parsed) = serde_json::from_str::<Value>(trimmed) {
                return looks_like_valid_apply_patch_arguments_for_routing(Some(&parsed));
            }
            trimmed.contains("*** Begin Patch")
                || trimmed.contains("*** Update File:")
                || trimmed.contains("*** Add File:")
                || trimmed.contains("*** Delete File:")
        }
        Value::Object(map) => {
            let patch = map
                .get("patch")
                .and_then(Value::as_str)
                .or_else(|| map.get("input").and_then(Value::as_str))
                .unwrap_or("")
                .trim();
            !patch.is_empty()
                && (patch.contains("*** Begin Patch")
                    || patch.contains("*** Update File:")
                    || patch.contains("*** Add File:")
                    || patch.contains("*** Delete File:"))
        }
        _ => false,
    }
}

fn looks_like_valid_write_stdin_arguments_for_routing(raw_arguments: Option<&Value>) -> bool {
    let Some(value) = raw_arguments else {
        return false;
    };
    match value {
        Value::String(text) => {
            let trimmed = text.trim();
            if trimmed.is_empty() {
                return false;
            }
            if let Ok(parsed) = serde_json::from_str::<Value>(trimmed) {
                return looks_like_valid_write_stdin_arguments_for_routing(Some(&parsed));
            }
            false
        }
        Value::Object(map) => {
            let has_session = map.get("session_id").and_then(Value::as_i64).is_some()
                || map.get("sessionId").and_then(Value::as_i64).is_some();
            let chars = map
                .get("chars")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim();
            has_session && !chars.is_empty()
        }
        _ => false,
    }
}

fn looks_like_valid_shell_like_arguments_for_routing(raw_arguments: Option<&Value>) -> bool {
    let Some(value) = raw_arguments else {
        return false;
    };
    match value {
        Value::String(text) => {
            let trimmed = text.trim();
            if trimmed.is_empty() {
                return false;
            }
            if let Ok(parsed) = serde_json::from_str::<Value>(trimmed) {
                return looks_like_valid_shell_like_arguments_for_routing(Some(&parsed));
            }
            !trimmed.starts_with('{')
                && !trimmed.starts_with('[')
                && trimmed.split_whitespace().next().is_some()
        }
        Value::Object(map) => {
            if let Some(cmd) = map.get("cmd").and_then(Value::as_str) {
                return !cmd.trim().is_empty();
            }
            if let Some(command) = map.get("command") {
                if let Some(text) = command.as_str() {
                    return !text.trim().is_empty();
                }
                if let Some(items) = command.as_array() {
                    return items
                        .iter()
                        .any(|item| item.as_str().is_some_and(|text| !text.trim().is_empty()));
                }
            }
            false
        }
        _ => false,
    }
}

fn canonicalize_tool_name(raw_name: &str) -> String {
    let trimmed = raw_name.trim();
    if let Some(marker_index) = trimmed.find("arg_") {
        if marker_index > 0 {
            return trimmed[..marker_index].to_string();
        }
    }
    trimmed.to_string()
}

fn parse_tool_arguments(raw_arguments: Option<&Value>) -> Option<Value> {
    let raw = raw_arguments?;
    if let Some(text) = raw.as_str() {
        if let Ok(parsed) = serde_json::from_str::<Value>(text) {
            return Some(parsed);
        }
        return Some(Value::String(text.to_string()));
    }
    Some(raw.clone())
}

fn extract_command_text(args: Option<&Value>) -> String {
    let Some(value) = args else {
        return String::new();
    };
    if let Some(text) = value.as_str() {
        return text.to_string();
    }
    if let Some(items) = value.as_array() {
        return items
            .iter()
            .filter_map(|item| item.as_str().map(str::to_string))
            .collect::<Vec<_>>()
            .join(" ");
    }
    let Some(record) = value.as_object() else {
        return String::new();
    };
    for (key, _) in COMMAND_TEXT_CANDIDATE_FIELDS {
        if let Some(text) = record.get(*key).and_then(Value::as_str) {
            if !text.trim().is_empty() {
                return text.to_string();
            }
        }
        if let Some(items) = record.get(*key).and_then(Value::as_array) {
            let joined = items
                .iter()
                .filter_map(|item| item.as_str().map(str::to_string))
                .collect::<Vec<_>>()
                .join(" ");
            if !joined.trim().is_empty() {
                return joined;
            }
        }
    }
    if let Some(text) = record.get("args").and_then(Value::as_str) {
        return text.to_string();
    }
    if let Some(items) = record.get("args").and_then(Value::as_array) {
        return items
            .iter()
            .filter_map(|item| item.as_str().map(str::to_string))
            .collect::<Vec<_>>()
            .join(" ");
    }
    String::new()
}

fn build_command_snippet(command_text: &str) -> Option<String> {
    let collapsed = command_text
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let trimmed = collapsed.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.chars().count() <= 80 {
        return Some(trimmed.to_string());
    }
    Some(trimmed.chars().take(80).collect::<String>() + "…")
}

type ToolRule = (
    &'static str,
    Option<&'static str>,
    &'static [(&'static str, bool)],
    &'static [(&'static str, bool)],
    &'static [(&'static str, bool)],
    bool,
);

// First match wins, including overlapping names such as web_search_grep.
// @table:decisions object=ToolCategory module=route-classifier
const TOOL_RULES: &[ToolRule] = &[
    (
        "websearch",
        Some("websearch"),
        &[],
        WEB_TOOL_KEYWORDS,
        &[],
        false,
    ),
    ("coding", Some("coding"), WRITE_TOOL_EXACT, &[], &[], false),
    (
        "thinking",
        Some("thinking"),
        THINKING_TOOL_EXACT,
        &[],
        &[],
        false,
    ),
    (
        "search",
        Some("search"),
        SEARCH_TOOL_EXACT,
        SEARCH_TOOL_KEYWORDS,
        SEARCH_TOOL_PREFIXES,
        false,
    ),
    ("other", None, &[], &[], &[], true),
];

fn tool_rule_matches(rule: &ToolRule, name: &str, shell_category: Option<&str>) -> bool {
    let (_, shell, exact, keywords, prefixes, terminal) = *rule;
    let shell_matches = shell.is_some_and(|expected| shell_category == Some(expected));
    let exact_matches = ordered(exact, |(item, enabled)| *enabled && *item == name).is_some();
    let keyword_matches =
        ordered(keywords, |(word, enabled)| *enabled && name.contains(word)).is_some();
    let prefix_matches = ordered(prefixes, |(prefix, enabled)| {
        *enabled && name.starts_with(prefix)
    })
    .is_some();
    shell_matches || exact_matches || keyword_matches || prefix_matches || terminal
}

fn categorize_tool_name(name: &str, shell_category: Option<&str>) -> &'static str {
    ordered(TOOL_RULES, |rule| {
        tool_rule_matches(rule, name, shell_category)
    })
    .expect("tool categories require a terminal ordinary rule")
    .0
}

#[test]
fn ordinary_tools_consume_the_terminal_category() {
    let observed = classify_tool_call("calculate_total", None).unwrap();
    assert_eq!(observed.category, TOOL_RULES.last().unwrap().0);
}
