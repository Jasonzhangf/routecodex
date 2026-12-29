//! Gemini provider SSE frame classification shared across runtime relay/direct.
use crate::provider_sse_outcome::{
    classify_provider_error_object, has_non_empty_string, ProviderSseFrameOutcome,
};
use serde_json::Value;

pub fn classify_provider_gemini_json_event(
    event: &Value,
    prompt_blocked: bool,
) -> Result<ProviderSseFrameOutcome, String> {
    if event.get("error").is_some() {
        return classify_provider_error_object(event, "gemini_provider_error");
    }
    if event.get("candidates").is_none() && prompt_blocked {
        return Ok(ProviderSseFrameOutcome::TerminalWithoutOutput);
    }
    let candidates = event
        .get("candidates")
        .and_then(Value::as_array)
        .ok_or_else(|| "provider Gemini SSE event requires candidates array".to_string())?;
    let mut has_output = false;
    let mut terminal = prompt_blocked;
    for candidate in candidates {
        let candidate = candidate
            .as_object()
            .ok_or_else(|| "provider Gemini candidate must be an object".to_string())?;
        if let Some(finish_reason) = candidate.get("finishReason") {
            match finish_reason {
                Value::Null => {}
                Value::String(value) if !value.trim().is_empty() => terminal = true,
                _ => {
                    return Err(
                        "provider Gemini finishReason must be null or a non-empty string"
                            .to_string(),
                    )
                }
            }
        }
        let Some(content) = candidate.get("content") else {
            continue;
        };
        let content = content
            .as_object()
            .ok_or_else(|| "provider Gemini candidate content must be an object".to_string())?;
        let Some(parts) = content.get("parts") else {
            continue;
        };
        let parts = parts.as_array().ok_or_else(|| {
            "provider Gemini candidate content.parts must be an array".to_string()
        })?;
        for part in parts {
            let part = part
                .as_object()
                .ok_or_else(|| "provider Gemini content part must be an object".to_string())?;
            has_output |= has_non_empty_string(part.get("text"));
            has_output |= non_empty_object(part.get("functionCall"));
            has_output |= non_empty_object(part.get("inlineData"));
            has_output |= non_empty_object(part.get("executableCode"));
            has_output |= non_empty_object(part.get("codeExecutionResult"));
        }
    }
    Ok(match (has_output, terminal) {
        (true, true) => ProviderSseFrameOutcome::Terminal,
        (false, true) => ProviderSseFrameOutcome::TerminalWithoutOutput,
        (true, false) => ProviderSseFrameOutcome::StartClientStream,
        (false, false) => ProviderSseFrameOutcome::ContinueBuffering,
    })
}

fn non_empty_object(value: Option<&Value>) -> bool {
    value
        .and_then(Value::as_object)
        .is_some_and(|object| !object.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn terminal_without_output_matches_prompt_block() {
        let event = json!({
            "promptFeedback": {"blockReason": "SAFETY"},
            "usageMetadata": {"promptTokenCount": 3}
        });
        assert_eq!(
            classify_provider_gemini_json_event(&event, true).unwrap(),
            ProviderSseFrameOutcome::TerminalWithoutOutput
        );
    }

    #[test]
    fn finish_reason_and_parts_classify_terminal_with_output() {
        let event = json!({
            "candidates": [{
                "finishReason": "STOP",
                "content": {"parts": [{"text": "hi"}, {"functionCall": {"name": "f"}}]}
            }]
        });
        assert_eq!(
            classify_provider_gemini_json_event(&event, false).unwrap(),
            ProviderSseFrameOutcome::Terminal
        );
    }
}
