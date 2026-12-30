//! Pure protocol fixtures for provider-request dry-run handling.
//!
//! Terminal payload shaping and captured provider-response snapshot parsing
//! are protocol data rules; runtime keeps the offline `ResponsesTransport`
//! adapter that captures the outgoing projection and constructs raw responses.

use serde_json::{json, Value};

pub fn provider_request_url_path(url: &str) -> String {
    url.split('?')
        .next()
        .unwrap_or(url)
        .trim_end_matches('/')
        .to_string()
}

pub fn provider_request_dry_run_response_payload(
    url: &str,
    model: Value,
    responses_payload: &Value,
) -> Value {
    let text = "routecodex provider-request dry-run stopped before provider send";
    let path = provider_request_url_path(url);
    if path.ends_with("/v1/messages") {
        return json!({
            "type": "message",
            "role": "assistant",
            "model": model,
            "content": [{"type":"text","text":text}],
            "stop_reason": "end_turn"
        });
    }
    if path.ends_with("/chat/completions") {
        return json!({
            "object": "chat.completion",
            "model": model,
            "choices": [{
                "index": 0,
                "message": {"role":"assistant","content":text},
                "finish_reason": "stop"
            }]
        });
    }
    if path.ends_with("/v1/responses") || path.ends_with("/responses") {
        return json!({
            "object": "response",
            "status": "completed",
            "output_text": text,
            "output": [{"type":"output_text","text":text}]
        });
    }
    responses_payload.clone()
}

pub fn is_captured_provider_response_snapshot(payload: &Value) -> bool {
    payload.get("object").and_then(Value::as_str)
        == Some("routecodex.v3.provider_response_snapshot")
        && payload.get("stage").and_then(Value::as_str) == Some("provider-response")
}

#[derive(Debug, PartialEq)]
pub enum CapturedProviderResponse<'a> {
    Sse { status: u16, raw_sse: &'a str },
    Json { status: u16, body: &'a Value },
}

pub fn captured_provider_response_snapshot<'a>(
    payload: &'a Value,
) -> Option<Result<CapturedProviderResponse<'a>, String>> {
    if !is_captured_provider_response_snapshot(payload) {
        return None;
    }
    let status = payload
        .get("status")
        .and_then(Value::as_u64)
        .and_then(|status| u16::try_from(status).ok())
        .unwrap_or(200);
    let response = match payload.get("bodyKind").and_then(Value::as_str) {
        Some("sse") => payload
            .get("rawSse")
            .and_then(Value::as_str)
            .filter(|raw_sse| !raw_sse.is_empty())
            .ok_or_else(|| "captured provider SSE response requires non-empty rawSse".to_string())
            .map(|raw_sse| CapturedProviderResponse::Sse { status, raw_sse }),
        Some("json") => payload
            .get("body")
            .ok_or_else(|| "captured provider JSON response requires body".to_string())
            .map(|body| CapturedProviderResponse::Json { status, body }),
        Some(body_kind) => Err(format!(
            "captured provider response bodyKind must be sse or json, got {body_kind}"
        )),
        None => Err("captured provider response requires bodyKind".to_string()),
    };
    Some(response)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminal_payload_routes_by_endpoint_path_and_keeps_wire_model() {
        let anthropic = provider_request_dry_run_response_payload(
            "http://provider.invalid/anthropic/v1/messages?beta=true",
            json!("wire-model"),
            &json!({"unused": true}),
        );
        assert_eq!(anthropic["type"], "message");
        assert_eq!(anthropic["stop_reason"], "end_turn");
        assert_eq!(anthropic["model"], "wire-model");
        assert_eq!(
            anthropic["content"][0]["text"],
            "routecodex provider-request dry-run stopped before provider send"
        );
        assert!(anthropic.get("id").is_none());
        assert!(anthropic.get("previous_response_id").is_none());

        let chat = provider_request_dry_run_response_payload(
            "http://provider.invalid/v1/chat/completions?x=1",
            json!("chat-model"),
            &json!({"unused": true}),
        );
        assert_eq!(chat["object"], "chat.completion");
        assert_eq!(chat["choices"][0]["finish_reason"], "stop");
        assert_eq!(chat["model"], "chat-model");

        for url in [
            "http://provider.invalid/v1/responses",
            "http://provider.invalid/responses/",
        ] {
            let responses = provider_request_dry_run_response_payload(
                url,
                json!("responses-model"),
                &json!({"unused": true}),
            );
            assert_eq!(responses["object"], "response");
            assert_eq!(responses["status"], "completed");
            assert_eq!(
                responses["output_text"],
                "routecodex provider-request dry-run stopped before provider send"
            );
        }

        let passthrough = provider_request_dry_run_response_payload(
            "http://provider.invalid/other",
            json!("model"),
            &json!({"kept": true}),
        );
        assert_eq!(passthrough, json!({"kept": true}));
    }

    #[test]
    fn captured_snapshot_parses_sse_json_and_preserves_errors() {
        let sse = json!({
            "object": "routecodex.v3.provider_response_snapshot",
            "stage": "provider-response",
            "status": 201,
            "bodyKind": "sse",
            "rawSse": "data: {}\n\n"
        });
        assert_eq!(
            captured_provider_response_snapshot(&sse).unwrap().unwrap(),
            CapturedProviderResponse::Sse {
                status: 201,
                raw_sse: "data: {}\n\n"
            }
        );

        let body = json!({"ok": true});
        let json_snapshot = json!({
            "object": "routecodex.v3.provider_response_snapshot",
            "stage": "provider-response",
            "status": 99999,
            "bodyKind": "json",
            "body": body
        });
        assert_eq!(
            captured_provider_response_snapshot(&json_snapshot)
                .unwrap()
                .unwrap(),
            CapturedProviderResponse::Json {
                status: 200,
                body: &body
            }
        );

        assert!(captured_provider_response_snapshot(&json!({"object": "other"})).is_none());
        for (payload, expected) in [
            (
                json!({"object":"routecodex.v3.provider_response_snapshot","stage":"provider-response","bodyKind":"sse","rawSse":""}),
                "captured provider SSE response requires non-empty rawSse",
            ),
            (
                json!({"object":"routecodex.v3.provider_response_snapshot","stage":"provider-response","bodyKind":"json"}),
                "captured provider JSON response requires body",
            ),
            (
                json!({"object":"routecodex.v3.provider_response_snapshot","stage":"provider-response","bodyKind":"xml"}),
                "captured provider response bodyKind must be sse or json, got xml",
            ),
            (
                json!({"object":"routecodex.v3.provider_response_snapshot","stage":"provider-response"}),
                "captured provider response requires bodyKind",
            ),
        ] {
            assert_eq!(
                captured_provider_response_snapshot(&payload)
                    .unwrap()
                    .unwrap_err(),
                expected
            );
        }
    }
}
