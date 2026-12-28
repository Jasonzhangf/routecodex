/// One HTTP error-body adapter. Style changes the legacy diagnostic fallback
/// only; actual HTTP bytes and status remain in the external witness.
pub(crate) fn decode_provider_http_error(
    status: u16,
    body: &[u8],
    code_style: bool,
) -> serde_json::Value {
    match serde_json::from_slice(body) {
        Ok(value) => value,
        Err(error) => {
            let empty = body.is_empty();
            let message = if empty {
                format!("provider returned HTTP {status}")
            } else {
                format!("provider returned HTTP {status} with malformed JSON error body: {error}")
            };
            let mut detail = serde_json::Map::new();
            detail.insert("message".into(), message.into());
            let (key, code) = if code_style {
                (
                    "code",
                    if empty {
                        "provider_http_status"
                    } else {
                        "provider_error_body_malformed"
                    },
                )
            } else {
                ("type", "provider_error")
            };
            detail.insert(key.into(), code.into());
            serde_json::json!({"error": detail})
        }
    }
}
