//! Pure recognition: callers supply only complete, genuine provider HTTP errors.
use crate::CompatPath;
use serde_json::Value;

/// Resolve explicit paths only, never search recursively for a matching leaf.
/// Unknown extensions must identify a scalar optional leaf outside core content.
pub fn resolve_optional_path(payload: &Value, rejected: &str) -> Option<CompatPath> {
    let rejected = rejected
        .trim()
        .strip_prefix("body.")
        .unwrap_or(rejected.trim());
    let pointer = if rejected.starts_with('/') {
        rejected.to_owned()
    } else {
        let s = rejected.strip_prefix("$.").unwrap_or(rejected);
        // A dotted identifier can mean either a literal key or a nested path.
        // Require a pointer if the provider's spelling could denote both.
        if s.contains('.') && payload.get(s).is_some() {
            return None;
        }
        if s.is_empty()
            || !s
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
        {
            return None;
        }
        format!(
            "/{}",
            s.split('.')
                .map(|s| s.replace('~', "~0").replace('/', "~1"))
                .collect::<Vec<_>>()
                .join("/")
        )
    };
    let path = CompatPath::new(pointer).ok()?;
    let tokens = path.tokens().ok()?;
    // Conservative semantic boundary, including alternate protocol spellings.
    const CORE: &[&str] = &[
        "model",
        "messages",
        "input",
        "tools",
        "tool_choice",
        "previous_response_id",
        "stream",
        "response_format",
        "contents",
        "system",
        "system_instruction",
        "systemInstruction",
        "system_instructions",
        "instructions",
        "content",
        "parts",
        "parameters",
        "schema",
        "arguments",
        "call_id",
        "call_ids",
        "tool_call_id",
        "tool_calls",
        "function_call",
        "functionCall",
        "functionResponse",
        "functionDeclarations",
        "toolConfig",
        "tool_config",
        "output",
        "results",
        "tool_results",
    ];
    if tokens.iter().any(|t| CORE.contains(&t.as_str())) {
        return None;
    }
    let value = payload.pointer(path.as_str())?;
    let (parent, _) = path.as_str().rsplit_once('/')?;
    if !payload.pointer(parent)?.is_object() {
        return None;
    }
    let known_container =
        tokens.len() == 1 && matches!(tokens[0].as_str(), "metadata" | "stream_options");
    if (value.is_object() || value.is_array()) && !known_container {
        return None;
    }
    Some(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn learned_compat_cannot_remove_execution_continuation_or_response_controls() {
        for field in [
            "tool_choice",
            "previous_response_id",
            "stream",
            "response_format",
            "instructions",
        ] {
            let payload = json!({(field): "protected", "optional_extension": true});
            assert!(resolve_optional_path(&payload, field).is_none(), "{field}");
            assert!(
                recognize_unsupported_parameter(
                    400,
                    &json!({"error": {"message": format!("Unknown parameter: '{field}'")}}),
                    &payload,
                )
                .is_none(),
                "{field}"
            );
            assert!(resolve_optional_path(&payload, "optional_extension").is_some());
        }
    }
}

pub fn recognize_unsupported_parameter(
    status: u16,
    body: &Value,
    payload: &Value,
) -> Option<CompatPath> {
    if !matches!(status, 400 | 422) {
        return None;
    }
    let mut candidates = Vec::new();
    if let Some(details) = body.get("detail").and_then(Value::as_array) {
        for detail in details {
            if !matches!(
                detail.get("type").and_then(Value::as_str),
                Some("extra_forbidden" | "value_error.extra")
            ) {
                continue;
            }
            let loc = detail.get("loc")?.as_array()?;
            let mut segments = Vec::new();
            for (i, segment) in loc.iter().enumerate() {
                let text = segment.as_str()?;
                if i == 0 && text == "body" {
                    continue;
                }
                segments.push(text.replace('~', "~0").replace('/', "~1"));
            }
            candidates.push(format!("/{}", segments.join("/")));
        }
    }
    let message = body
        .pointer("/error/message")
        .or_else(|| body.get("message"))
        .and_then(Value::as_str)
        .or_else(|| body.as_str());
    if let Some(message) = message {
        // Anchored, deliberately narrow evidence patterns. Not an invalid-value classifier.
        static PATTERNS: std::sync::OnceLock<Vec<regex::Regex>> = std::sync::OnceLock::new();
        for re in PATTERNS.get_or_init(|| [
            r#"(?i)^\s*Unknown parameter:\s*['"]?([A-Za-z0-9_./~-]+)['"]?\s*[.!]?\s*$"#,
            r#"(?i)^\s*Unrecognized request argument supplied:\s*['"]?([A-Za-z0-9_./~-]+)['"]?\s*[.!]?\s*$"#,
            r#"(?i)^\s*['"]?([A-Za-z0-9_./~-]+)['"]? is not supported\s*[.!]?\s*$"#,
        ].into_iter().map(|pattern| regex::Regex::new(pattern).expect("constant recognizer")).collect()) {
            if let Some(captures) = re.captures(message) {
                candidates.push(captures[1].trim_end_matches('.').into());
            }
        }
    }
    let paths = candidates
        .iter()
        .map(|p| resolve_optional_path(payload, p))
        .collect::<Option<std::collections::BTreeSet<_>>>()?;
    if paths.len() == 1 {
        paths.into_iter().next()
    } else {
        None
    }
}
