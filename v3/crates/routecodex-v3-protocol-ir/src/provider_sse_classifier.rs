//! Provider SSE JSON frame classifiers shared by runtime relay/direct paths.
use crate::provider_sse_outcome::{
    classify_provider_error_object, has_non_empty_string, ProviderSseFrameOutcome,
};
use serde_json::Value;

const ANTHROPIC_CITATION_DELTA_TYPES: &[(&str, bool)] = &[("citations_delta", true)];

pub fn classify_provider_anthropic_sse_json_event(
    event: &Value,
) -> Result<ProviderSseFrameOutcome, String> {
    let event_type = event
        .get("type")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| "provider Anthropic SSE event requires a non-empty type".to_string())?;
    match event_type {
        "error" => classify_provider_error_object(event, "anthropic_provider_error"),
        "message_start" => {
            let message = event
                .get("message")
                .and_then(Value::as_object)
                .ok_or_else(|| {
                    "provider Anthropic message_start requires message object".to_string()
                })?;
            let has_output = match message.get("content") {
                None | Some(Value::Null) => false,
                Some(Value::Array(content)) => {
                    let mut has_output = false;
                    for block in content {
                        has_output |= anthropic_content_block_has_client_output(block)?;
                    }
                    has_output
                }
                Some(_) => true,
            };
            Ok(if has_output {
                ProviderSseFrameOutcome::StartClientStream
            } else {
                ProviderSseFrameOutcome::ContinueBuffering
            })
        }
        "content_block_start" => {
            let block = event.get("content_block").ok_or_else(|| {
                "provider Anthropic content_block_start requires content_block object".to_string()
            })?;
            Ok(if anthropic_content_block_has_client_output(block)? {
                ProviderSseFrameOutcome::StartClientStream
            } else {
                ProviderSseFrameOutcome::ContinueBuffering
            })
        }
        "content_block_delta" => {
            let delta = event
                .get("delta")
                .and_then(Value::as_object)
                .ok_or_else(|| {
                    "provider Anthropic content_block_delta requires delta object".to_string()
                })?;
            let delta_type = delta.get("type").and_then(Value::as_str).ok_or_else(|| {
                "provider Anthropic content_block_delta requires delta.type".to_string()
            })?;
            let has_output = if let Some(row) = routecodex_v3_config::table_fsm::select(
                routecodex_v3_config::anthropic_delta_fields::ANTHROPIC_DELTA_FIELD_TABLE,
                |row| row.0 == delta_type,
            ) {
                let field = row.1;
                let value = if field == "thinking" {
                    delta.get("thinking").or_else(|| delta.get("text"))
                } else {
                    delta.get(field)
                };
                has_string(value)?
            } else if routecodex_v3_config::table_fsm::select(
                ANTHROPIC_CITATION_DELTA_TYPES,
                |&(row, _)| row == delta_type,
            )
            .is_some()
            {
                delta.get("citation").is_some()
            } else {
                eprintln!(
                    "[v3-sse-warning] protocol=anthropic stage=content_block_delta delta_type={delta_type:?} reason=unregistered_delta_ignored"
                );
                false
            };
            Ok(if has_output {
                ProviderSseFrameOutcome::StartClientStream
            } else {
                ProviderSseFrameOutcome::ContinueBuffering
            })
        }
        "content_block_stop" | "message_delta" => Ok(ProviderSseFrameOutcome::ContinueBuffering),
        "message_stop" => Ok(ProviderSseFrameOutcome::TerminalWithoutOutput),
        "ping" => Err("provider Anthropic ping must be classified as keepalive".to_string()),
        other => {
            if other.starts_with("response.") {
                return Err(format!(
                    "provider Anthropic SSE event type {other:?} belongs to Responses protocol"
                ));
            }
            eprintln!(
                "[v3-sse-warning] protocol=anthropic stage=provider_sse_json_codec event_type={other:?} reason=unregistered_event_ignored"
            );
            Ok(ProviderSseFrameOutcome::ContinueBuffering)
        }
    }
}

fn anthropic_content_block_has_client_output(block: &Value) -> Result<bool, String> {
    let block = block
        .as_object()
        .ok_or_else(|| "provider Anthropic content block must be an object".to_string())?;
    let block_type = block
        .get("type")
        .and_then(Value::as_str)
        .ok_or_else(|| "provider Anthropic content block requires type".to_string())?;
    match block_type {
        "text" => has_string(block.get("text")),
        "thinking" => {
            let has_thinking = has_string(block.get("thinking"))?;
            let has_signature = match block.get("signature") {
                Some(signature) => has_string(Some(signature))?,
                None => false,
            };
            Ok(has_thinking || has_signature)
        }
        "redacted_thinking" => has_string(block.get("data")),
        "tool_use" => {
            if !has_non_empty_string(block.get("id")) || !has_non_empty_string(block.get("name")) {
                return Err(
                    "provider Anthropic tool_use block requires non-empty id and name".to_string(),
                );
            }
            Ok(true)
        }
        other => {
            eprintln!(
                "[v3-sse-warning] protocol=anthropic stage=content_block block_type={other:?} reason=unregistered_block_ignored"
            );
            Ok(false)
        }
    }
}

pub fn classify_provider_openai_chat_sse_json_event(
    event: &Value,
) -> Result<ProviderSseFrameOutcome, String> {
    if event.get("error").is_some() {
        return classify_provider_error_object(event, "openai_chat_provider_error");
    }
    if event.get("object").and_then(Value::as_str) != Some("chat.completion.chunk") {
        return Err(
            "provider OpenAI Chat SSE event requires object=chat.completion.chunk".to_string(),
        );
    }
    let choices = event
        .get("choices")
        .and_then(Value::as_array)
        .ok_or_else(|| "provider OpenAI Chat SSE event requires choices array".to_string())?;
    let mut has_output = false;
    let mut terminal = false;
    for choice in choices {
        let choice = choice
            .as_object()
            .ok_or_else(|| "provider OpenAI Chat choice must be an object".to_string())?;
        if let Some(finish_reason) = choice.get("finish_reason") {
            if !finish_reason.is_null() {
                let reason = finish_reason.as_str().ok_or_else(|| {
                    "provider OpenAI Chat finish_reason must be a string".to_string()
                })?;
                terminal |= !reason.trim().is_empty();
            }
        }
        if let Some(delta) = choice.get("delta") {
            let delta = delta
                .as_object()
                .ok_or_else(|| "provider OpenAI Chat choice delta must be an object".to_string())?;
            has_output |= ["content", "reasoning_content", "reasoning"]
                .iter()
                .any(|field| has_non_empty_string(delta.get(*field)));
            if let Some(tool_calls) = delta.get("tool_calls") {
                let tool_calls = tool_calls.as_array().ok_or_else(|| {
                    "provider OpenAI Chat delta.tool_calls must be an array".to_string()
                })?;
                has_output |= !tool_calls.is_empty();
            }
            if let Some(function_call) = delta.get("function_call") {
                let function_call = function_call.as_object().ok_or_else(|| {
                    "provider OpenAI Chat delta.function_call must be an object".to_string()
                })?;
                has_output |= ["name", "arguments"]
                    .iter()
                    .any(|field| has_non_empty_string(function_call.get(*field)));
            }
        }
    }
    Ok(match (has_output, terminal) {
        (true, true) => ProviderSseFrameOutcome::Terminal,
        (false, true) => ProviderSseFrameOutcome::TerminalWithoutOutput,
        (true, false) => ProviderSseFrameOutcome::StartClientStream,
        (false, false) => ProviderSseFrameOutcome::ContinueBuffering,
    })
}

fn has_string(value: Option<&Value>) -> Result<bool, String> {
    value
        .map(|value| {
            value
                .as_str()
                .map(|value| !value.is_empty())
                .ok_or_else(|| "provider SSE output field must be a string".to_string())
        })
        .unwrap_or_else(|| Err("provider SSE output field is missing".to_string()))
}
