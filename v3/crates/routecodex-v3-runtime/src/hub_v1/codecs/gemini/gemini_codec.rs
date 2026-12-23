use super::{V3HubEntryProtocol, V3HubProviderWireProtocol};
use serde_json::{Map, Value};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum V3GeminiCodecError {
    #[error("Gemini codec accepts only the Gemini entry protocol")]
    EntryProtocolNotGemini,
    #[error("Gemini codec accepts only the Gemini provider protocol")]
    ProviderProtocolNotGemini,
    #[error("Gemini codec payload must be an object")]
    PayloadNotObject,
    #[error("Gemini request contents must be an array")]
    ContentsNotArray,
    #[error("Gemini content parts must be an array")]
    PartsNotArray,
    #[error("Gemini response candidates must be an array")]
    CandidatesNotArray,
    #[error("Gemini provider error requires error.message")]
    MalformedProviderError,
}

pub fn validate_v3_gemini_client_input_payload(
    payload: &Value,
    entry_protocol: V3HubEntryProtocol,
) -> Result<(), V3GeminiCodecError> {
    if entry_protocol != V3HubEntryProtocol::Gemini {
        return Err(V3GeminiCodecError::EntryProtocolNotGemini);
    }
    validate_request(payload)
}

pub fn validate_v3_gemini_provider_response_payload(
    payload: &Value,
    provider_protocol: V3HubProviderWireProtocol,
) -> Result<(), V3GeminiCodecError> {
    if provider_protocol != V3HubProviderWireProtocol::Gemini {
        return Err(V3GeminiCodecError::ProviderProtocolNotGemini);
    }
    validate_response(payload)
}

fn validate_request(payload: &Value) -> Result<(), V3GeminiCodecError> {
    let contents = payload
        .get("contents")
        .and_then(Value::as_array)
        .ok_or(V3GeminiCodecError::ContentsNotArray)?;
    for content in contents {
        content
            .get("parts")
            .and_then(Value::as_array)
            .ok_or(V3GeminiCodecError::PartsNotArray)?;
    }
    Ok(())
}

fn validate_response(payload: &Value) -> Result<(), V3GeminiCodecError> {
    if payload.get("error").is_some() {
        return validate_provider_error(payload);
    }
    if payload.get("candidates").is_none() && super::v3_gemini_prompt_feedback_is_terminal(payload)
    {
        return Ok(());
    }
    let candidates = payload
        .get("candidates")
        .and_then(Value::as_array)
        .ok_or(V3GeminiCodecError::CandidatesNotArray)?;
    for candidate in candidates {
        // A confirmed provider filter terminal (SAFETY/RECITATION/...) may
        // report the filter without any output container. Accept the genuinely
        // missing content/parts without inventing an empty one; a present but
        // malformed parts value, and an ordinary candidate such as empty STOP,
        // keep the strict array requirement.
        let parts = candidate
            .get("content")
            .and_then(|content| content.get("parts"));
        let parts = match parts {
            Some(parts) => parts.as_array().ok_or(V3GeminiCodecError::PartsNotArray)?,
            None if super::v3_gemini_candidate_finish_reason_is_filter(
                candidate.get("finishReason").and_then(Value::as_str),
            ) =>
            {
                continue;
            }
            None => return Err(V3GeminiCodecError::PartsNotArray),
        };
        for part in parts {
            require_object(part)?;
        }
    }
    Ok(())
}

fn validate_provider_error(payload: &Value) -> Result<(), V3GeminiCodecError> {
    let valid = payload
        .get("error")
        .and_then(Value::as_object)
        .and_then(|error| error.get("message"))
        .and_then(Value::as_str)
        .is_some_and(|message| !message.is_empty());
    if valid {
        Ok(())
    } else {
        Err(V3GeminiCodecError::MalformedProviderError)
    }
}

fn require_object(payload: &Value) -> Result<&Map<String, Value>, V3GeminiCodecError> {
    payload
        .as_object()
        .ok_or(V3GeminiCodecError::PayloadNotObject)
}

#[cfg(test)]
mod gemini_codec_response_validation_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn filter_candidate_without_content_is_accepted_but_empty_stop_is_not() {
        // A confirmed provider filter terminal may omit output content/parts;
        // the codec must not reject it downstream of the shared admission.
        for reason in ["SAFETY", "RECITATION"] {
            let payload = json!({"candidates":[{"index":0,"finishReason":reason}]});
            assert_eq!(
                validate_v3_gemini_provider_response_payload(
                    &payload,
                    V3HubProviderWireProtocol::Gemini,
                ),
                Ok(()),
                "filter candidate {reason} without content must be accepted"
            );
        }
        // Real malformed populated content stays rejected even on a filter
        // candidate: only the missing container is exempted.
        assert_eq!(
            validate_v3_gemini_provider_response_payload(
                &json!({"candidates":[{"index":0,"content":{"parts":"nope"},"finishReason":"SAFETY"}]}),
                V3HubProviderWireProtocol::Gemini,
            ),
            Err(V3GeminiCodecError::PartsNotArray),
        );
        // Ordinary empty STOP keeps its strict output requirement.
        assert_eq!(
            validate_v3_gemini_provider_response_payload(
                &json!({"candidates":[{"index":0,"finishReason":"STOP"}]}),
                V3HubProviderWireProtocol::Gemini,
            ),
            Err(V3GeminiCodecError::PartsNotArray),
        );
        assert_eq!(
            validate_v3_gemini_provider_response_payload(
                &json!({"candidates":[{"index":0,"content":{"role":"model","parts":[]},"finishReason":"STOP"}]}),
                V3HubProviderWireProtocol::Gemini,
            ),
            Ok(()),
        );
    }
}
