//! OpenAI Chat protocol shape validation.
//!
//! Runtime protocol identity and transport intent enums stay at the runtime
//! boundary and are passed in as booleans; the validation rules and error
//! classification are protocol-neutral and owned here.

use serde_json::{Map, Value};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum V3OpenAiChatCodecError {
    #[error("OpenAI Chat codec accepts only the OpenAI Chat entry protocol")]
    EntryProtocolNotOpenAiChat,
    #[error("OpenAI Chat codec accepts only the OpenAI Chat provider protocol")]
    ProviderProtocolNotOpenAiChat,
    #[error("OpenAI Chat codec payload must be an object")]
    PayloadNotObject,
    #[error("OpenAI Chat request messages must be an array")]
    MessagesNotArray,
    #[error("OpenAI Chat response choices must be an array")]
    ChoicesNotArray,
    #[error("OpenAI Chat SSE event is malformed")]
    MalformedSseEvent,
    #[error("OpenAI Chat provider error requires error.message")]
    MalformedProviderError,
}

pub fn validate_v3_openai_chat_client_input_payload(
    payload: &Value,
    entry_protocol_is_openai_chat: bool,
) -> Result<(), V3OpenAiChatCodecError> {
    if !entry_protocol_is_openai_chat {
        return Err(V3OpenAiChatCodecError::EntryProtocolNotOpenAiChat);
    }
    validate_request(payload)
}

pub fn validate_v3_openai_chat_provider_response_payload(
    payload: &Value,
    provider_protocol_is_openai_chat: bool,
    transport_is_sse: bool,
) -> Result<(), V3OpenAiChatCodecError> {
    if !provider_protocol_is_openai_chat {
        return Err(V3OpenAiChatCodecError::ProviderProtocolNotOpenAiChat);
    }
    if transport_is_sse {
        validate_sse_event(payload)
    } else {
        validate_json_response(payload)
    }
}

fn validate_request(payload: &Value) -> Result<(), V3OpenAiChatCodecError> {
    payload
        .get("messages")
        .and_then(Value::as_array)
        .ok_or(V3OpenAiChatCodecError::MessagesNotArray)?;
    Ok(())
}

fn validate_json_response(payload: &Value) -> Result<(), V3OpenAiChatCodecError> {
    if payload.get("error").is_some() {
        return validate_provider_error(payload);
    }
    let choices = payload
        .get("choices")
        .and_then(Value::as_array)
        .ok_or(V3OpenAiChatCodecError::ChoicesNotArray)?;
    for choice in choices {
        require_object(choice)?;
    }
    Ok(())
}

fn validate_sse_event(payload: &Value) -> Result<(), V3OpenAiChatCodecError> {
    let object = require_object(payload)?;
    if object.get("object").and_then(Value::as_str) != Some("chat.completion.chunk")
        || !matches!(object.get("choices"), Some(Value::Array(_)))
    {
        return Err(V3OpenAiChatCodecError::MalformedSseEvent);
    }
    Ok(())
}

fn validate_provider_error(payload: &Value) -> Result<(), V3OpenAiChatCodecError> {
    let message = payload
        .get("error")
        .and_then(Value::as_object)
        .and_then(|error| error.get("message"));
    if crate::provider_sse_outcome::has_non_empty_string(message) {
        Ok(())
    } else {
        Err(V3OpenAiChatCodecError::MalformedProviderError)
    }
}

fn require_object(payload: &Value) -> Result<&Map<String, Value>, V3OpenAiChatCodecError> {
    payload
        .as_object()
        .ok_or(V3OpenAiChatCodecError::PayloadNotObject)
}
