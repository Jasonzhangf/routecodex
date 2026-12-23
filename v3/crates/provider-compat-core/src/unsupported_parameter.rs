//! Pure recognition: callers supply only complete, genuine provider HTTP errors.
use crate::CompatPath;
use serde_json::Value;

fn protected_path(tokens: &[String], core: &[(&str, bool)]) -> Result<bool, &'static str> {
    tokens.iter().try_fold(false, |protected, token| {
        let row = routecodex_v3_fsm::find_rule(core, |(name, enabled)| {
            *enabled && *name == token.as_str()
        })?;
        Ok(protected || row.is_some())
    })
}

#[derive(Clone, Copy)]
enum Removal {
    Preserve,
    Learn,
}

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
    // @table:decisions object=UnsupportedParameterCoreFields module=provider-compat
    const CORE: &[(&str, bool)] = &[
        ("model", true),
        ("messages", true),
        ("input", true),
        ("tools", true),
        ("tool_choice", true),
        ("previous_response_id", true),
        ("stream", true),
        ("response_format", true),
        ("contents", true),
        ("system", true),
        ("system_instruction", true),
        ("systemInstruction", true),
        ("system_instructions", true),
        ("instructions", true),
        ("content", true),
        ("parts", true),
        ("parameters", true),
        ("schema", true),
        ("arguments", true),
        ("call_id", true),
        ("call_ids", true),
        ("tool_call_id", true),
        ("tool_calls", true),
        ("function_call", true),
        ("functionCall", true),
        ("functionResponse", true),
        ("functionDeclarations", true),
        ("toolConfig", true),
        ("tool_config", true),
        ("output", true),
        ("results", true),
        ("tool_results", true),
    ];
    // Conflicting declarations cannot grant permission to learn or remove.
    let protected = protected_path(&tokens, CORE).ok()?;
    let value = payload.pointer(path.as_str())?;
    let (parent, _) = path.as_str().rsplit_once('/')?;
    let parent = payload.pointer(parent)?;
    // Priority: protected ancestors override every optional extension rule.
    // @table:decisions object=unsupported_parameter_removal module=provider-compat
    let rules = [
        (protected, Removal::Preserve),
        (!parent.is_object(), Removal::Preserve),
        (path.as_str().eq("/metadata"), Removal::Learn),
        (path.as_str().eq("/stream_options"), Removal::Learn),
        (value.is_object() || value.is_array(), Removal::Preserve),
        (true, Removal::Learn),
    ];
    match routecodex_v3_fsm::ordered(&rules, |row| row.0)?.1 {
        Removal::Preserve => None,
        Removal::Learn => Some(path),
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
            // @table:decisions object=CompatUnsupportedDetailTypes module=provider-compat-parameters
            const COMPAT_UNSUPPORTED_DETAIL_TYPES: &[(&str, bool)] =
                &[("extra_forbidden", true), ("value_error.extra", true)];
            let detail_type = detail.get("type").and_then(Value::as_str);
            if !detail_type.is_some_and(|detail_type| {
                routecodex_v3_fsm::select(COMPAT_UNSUPPORTED_DETAIL_TYPES, |&(row, _)| {
                    row == detail_type
                })
                .is_some()
            }) {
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
        let patterns = PATTERNS.get_or_init(|| [
            r#"(?i)^\s*Unknown parameter:\s*['"]?([A-Za-z0-9_./~-]+)['"]?\s*[.!]?\s*$"#,
            r#"(?i)^\s*Unrecognized request argument supplied:\s*['"]?([A-Za-z0-9_./~-]+)['"]?\s*[.!]?\s*$"#,
            r#"(?i)^\s*['"]?([A-Za-z0-9_./~-]+)['"]? is not supported\s*[.!]?\s*$"#,
        ].into_iter().map(|pattern| regex::Regex::new(pattern).expect("constant recognizer")).collect());
        candidates.extend(routecodex_v3_fsm::matching_map(patterns, |pattern| {
            let captures = pattern.captures(message)?;
            Some(captures[1].trim_end_matches('.').to_owned())
        }));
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn conflicting_protection_is_distinct_from_an_unknown_extension() {
        let tokens = ["previous_response_id".to_owned()];
        assert_eq!(protected_path(&tokens, &[]), Ok(false));
        assert_eq!(
            protected_path(
                &tokens,
                &[
                    ("previous_response_id", true),
                    ("previous_response_id", true)
                ],
            ),
            Err("TABLE_RULE_AMBIGUOUS")
        );
    }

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
