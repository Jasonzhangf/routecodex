//! Protocol-neutral provider SSE frame classification outcome.
//!
//! Shared by protocol-specific stream classifiers so runtime/relay layers can
//! reason about buffering, client-stream start, terminal frames and failures
//! without duplicating an enum per protocol.

use serde_json::Value;

/// Shared predicate for non-empty string JSON fields across provider SSE classifiers.
pub fn has_non_empty_string(value: Option<&Value>) -> bool {
    value
        .and_then(Value::as_str)
        .is_some_and(|value| !value.is_empty())
}

/// Shared provider SSE error object projection for all protocol classifiers.
pub fn classify_provider_error_object(
    event: &Value,
    default_code: &str,
) -> Result<ProviderSseFrameOutcome, String> {
    let error = event
        .get("error")
        .and_then(Value::as_object)
        .ok_or_else(|| "provider SSE error event requires error object".to_string())?;
    let code = error
        .get("code")
        .or_else(|| error.get("type"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or(default_code);
    let message = error
        .get("message")
        .or_else(|| error.get("detail"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| "provider SSE error event requires a non-empty message".to_string())?;
    Ok(ProviderSseFrameOutcome::Failure {
        code: code.to_string(),
        message: message.to_string(),
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProviderSseFrameOutcome {
    ContinueBuffering,
    StartClientStream,
    Terminal,
    TerminalWithoutOutput,
    Failure { code: String, message: String },
}
