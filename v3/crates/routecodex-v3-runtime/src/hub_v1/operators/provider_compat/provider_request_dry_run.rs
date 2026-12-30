use futures_util::stream;
use routecodex_v3_protocol_ir::provider_request_dry_run::{
    captured_provider_response_snapshot, provider_request_dry_run_response_payload,
    CapturedProviderResponse,
};
use routecodex_v3_provider_responses::{
    ResponsesTransport, V3ProviderError, V3ProviderResp14Raw, V3ProviderResponseHeader,
    V3Transport13ResponsesHttpRequest,
};
use serde_json::Value;
use std::sync::{Arc, Mutex};

pub(crate) use routecodex_v3_protocol_ir::provider_request_dry_run::is_captured_provider_response_snapshot as is_captured_provider_response_for_dry_run;

#[derive(Debug)]
pub(crate) struct V3ProviderRequestDryRunNoNetworkTransport {
    response_payload: Value,
    captured_provider_request: Arc<Mutex<Option<Value>>>,
}

impl V3ProviderRequestDryRunNoNetworkTransport {
    pub(crate) fn new(
        response_payload: Value,
        captured_provider_request: Arc<Mutex<Option<Value>>>,
    ) -> Self {
        Self {
            response_payload,
            captured_provider_request,
        }
    }
}

fn response_body_error(
    request: &V3Transport13ResponsesHttpRequest,
    reason: String,
) -> V3ProviderError {
    V3ProviderError::ResponseBody {
        request_id: request.request_id().to_string(),
        provider_id: request.provider_id().to_string(),
        reason,
    }
}

#[async_trait::async_trait]
impl ResponsesTransport for V3ProviderRequestDryRunNoNetworkTransport {
    fn is_offline(&self) -> bool {
        true
    }

    async fn send(
        &self,
        request: V3Transport13ResponsesHttpRequest,
    ) -> Result<V3ProviderResp14Raw, V3ProviderError> {
        if let Ok(mut captured) = self.captured_provider_request.lock() {
            *captured = Some(request.provider_request_projection());
        }
        if let Some(response) =
            captured_provider_response_for_dry_run(&request, &self.response_payload)
        {
            return response;
        }
        let response_payload = provider_request_dry_run_response_payload(
            request.url(),
            request.body().get("model").cloned().unwrap_or(Value::Null),
            &self.response_payload,
        );
        Ok(V3ProviderResp14Raw::from_json(
            request.request_id(),
            request.provider_id(),
            200,
            vec![V3ProviderResponseHeader {
                name: "content-type".to_string(),
                value: b"application/json".to_vec(),
            }],
            serde_json::to_vec(&response_payload)
                .map_err(|error| response_body_error(&request, error.to_string()))?,
        ))
    }
}

/// Runtime transport adapter for captured dry-run snapshots: protocol-ir owns
/// snapshot parsing, runtime maps it into the concrete raw response type.
pub(crate) fn captured_provider_response_for_dry_run(
    request: &V3Transport13ResponsesHttpRequest,
    payload: &Value,
) -> Option<Result<V3ProviderResp14Raw, V3ProviderError>> {
    let snapshot = captured_provider_response_snapshot(payload)?;
    Some(
        snapshot
            .map_err(|reason| response_body_error(request, reason))
            .and_then(|snapshot| match snapshot {
                CapturedProviderResponse::Sse { status, raw_sse } => {
                    Ok(V3ProviderResp14Raw::from_sse(
                        request.request_id().to_string(),
                        request.provider_id().to_string(),
                        status,
                        vec![V3ProviderResponseHeader {
                            name: "content-type".to_string(),
                            value: b"text/event-stream".to_vec(),
                        }],
                        Box::pin(stream::iter(vec![Ok(raw_sse.as_bytes().to_vec().into())])),
                    ))
                }
                CapturedProviderResponse::Json { status, body } => serde_json::to_vec(body)
                    .map_err(|error| response_body_error(request, error.to_string()))
                    .map(|body| {
                        V3ProviderResp14Raw::from_json(
                            request.request_id(),
                            request.provider_id(),
                            status,
                            vec![V3ProviderResponseHeader {
                                name: "content-type".to_string(),
                                value: b"application/json".to_vec(),
                            }],
                            body,
                        )
                    }),
            }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use routecodex_v3_provider_responses::{
        build_v3_transport_13_responses_http_request_from_parts, V3ProviderAuthHandle,
        V3ProviderAuthSecretHandle, V3ResponsesStreamIntent,
    };
    use serde_json::json;

    fn dry_run_request() -> V3Transport13ResponsesHttpRequest {
        build_v3_transport_13_responses_http_request_from_parts(
            "req-dry-run",
            "anthropic_provider",
            "http://provider.invalid/anthropic/v1/messages?beta=true",
            V3ProviderAuthHandle {
                alias: "key".to_string(),
                secret: V3ProviderAuthSecretHandle::Environment("TEST_KEY".to_string()),
            },
            V3ResponsesStreamIntent::Json,
            json!({"model":"wire-model"}),
        )
        .expect("dry-run request")
    }

    #[test]
    fn dry_run_terminal_payload_is_protocol_compatible_without_continuation_id() {
        let request = dry_run_request();
        let payload = provider_request_dry_run_response_payload(
            request.url(),
            request.body().get("model").cloned().unwrap_or(Value::Null),
            &json!({"unused":true}),
        );
        assert_eq!(payload["type"], "message");
        assert_eq!(payload["stop_reason"], "end_turn");
        assert!(payload.get("id").is_none());
        assert!(payload.get("previous_response_id").is_none());
    }

    #[test]
    fn captured_snapshot_maps_to_concrete_raw_responses_and_preserves_errors() {
        let request = dry_run_request();
        assert!(captured_provider_response_for_dry_run(&request, &json!({})).is_none());

        let json_snapshot = json!({
            "object": "routecodex.v3.provider_response_snapshot",
            "stage": "provider-response",
            "status": 201,
            "bodyKind": "json",
            "body": {"ok": true}
        });
        let raw = captured_provider_response_for_dry_run(&request, &json_snapshot)
            .expect("snapshot must be recognized")
            .expect("json snapshot must map");
        assert_eq!(raw.request_id(), "req-dry-run");

        let sse_snapshot = json!({
            "object": "routecodex.v3.provider_response_snapshot",
            "stage": "provider-response",
            "status": 202,
            "bodyKind": "sse",
            "rawSse": "data: {}\n\n"
        });
        let raw = captured_provider_response_for_dry_run(&request, &sse_snapshot)
            .expect("snapshot must be recognized")
            .expect("sse snapshot must map");
        assert_eq!(raw.provider_id(), "anthropic_provider");

        let invalid = json!({
            "object": "routecodex.v3.provider_response_snapshot",
            "stage": "provider-response",
            "bodyKind": "xml"
        });
        let error = captured_provider_response_for_dry_run(&request, &invalid)
            .expect("snapshot must be recognized")
            .expect_err("invalid bodyKind must map to typed error");
        assert!(matches!(error, V3ProviderError::ResponseBody { .. }));
    }
}
