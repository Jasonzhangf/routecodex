//! relay_runtime_shared 跨子模块契约测试（样本与拆分前逐字一致）。

use super::*;
use crate::hub_v1::{V3HubEntryProtocol, V3RuntimeStreamObservation};
use routecodex_v3_error::{V3ErrorSourceKind, V3ExternalHttpWitness, V3_ERROR_CHAIN_NODE_IDS};
use routecodex_v3_provider_responses::{V3ProviderError, V3ProviderHttpFailure};
use routecodex_v3_sse::{SseIncrementalDecoder, SseTransportLimits};
use super::observability::observe_relay_client_sse_usage_chunk;


use futures_util::StreamExt;

#[test]
fn relay_client_frame_store_failure_retains_its_typed_error01_cause() {
    let cause = routecodex_v3_error::V3AttemptStoreError::LocalResourceExhausted(
        "provider SSE attempt exceeded its frame limit (6)".to_owned(),
    );
    let (failure, code) = provider_response_governance_failure(
        V3RelayCoreError::ResponseGovernance(
            crate::hub_v1::V3HubRelayResponseError::ClientFrameStoreFailed {
                error: cause.clone(),
            },
        ),
        "request",
        "provider",
    );
    assert_eq!(failure.status, 599);
    assert_eq!(
        code,
        Some(routecodex_v3_error::V3InternalErrorCode::V3RelayClientFrameProcessing)
    );
    let source = failure.attempt_source.expect("typed Error01 source");
    assert!(routecodex_v3_error::is_v3_recoverable_response_processing_source(&source));
    assert_eq!(source.source_stage, "V3ServerRespOutbound06ClientFrame");
    assert_eq!(
        source.internal_error.unwrap().client_frame_store_cause,
        Some(cause)
    );
}

#[test]
fn incomplete_provider_http_error_body_is_not_an_external_http_witness() {
    let response = routecodex_v3_provider_responses::V3ProviderHttpFailure {
        request_id: "req-body-read".into(),
        provider_id: "provider-a".into(),
        status: 429,
        headers: vec![],
        body: vec![],
        body_read_failure: Some("connection closed while reading body".into()),
    };
    let witness = external_http_witness(&response);
    // The response head was received, so the status is real evidence even
    // though the body read failed.
    assert_eq!(witness.status(), 429);
    assert_eq!(
        witness.body_read_failure(),
        Some("connection closed while reading body")
    );
    let failure = provider_http_body_read_failure(&response, "provider-a");
    assert_eq!(failure.status, 429);
    // The upstream did return HTTP 429; only its error body read failed.
    assert_eq!(failure.provider_status, Some(429));
    assert!(provider_failure_message(&failure).contains("connection closed while reading body"));
    assert!(failure.terminal_disposition.is_none());
}

#[test]
fn incomplete_http_body_records_the_new_response_head() {
    let prior = V3ExternalHttpWitness::new(429, vec![], b"rate limited".to_vec());
    let incomplete = V3ProviderHttpFailure {
        request_id: "req-next".into(),
        provider_id: "provider-b".into(),
        status: 400,
        headers: vec![],
        body: vec![],
        body_read_failure: Some("truncated body".into()),
    };
    let latest = external_http_witness(&incomplete);
    assert_eq!(latest.status(), 400);
    assert_eq!(latest.body_read_failure(), Some("truncated body"));
    assert_ne!(latest, prior);
}

#[test]
fn internal_transport_terminalization_keeps_typed_error_without_no_response() {
    let failure = provider_runtime_failure(
        V3ProviderError::InternalTransport {
            request_id: "req-internal".into(),
            provider_id: "provider-a".into(),
            lane: routecodex_v3_provider_responses::V3ProviderInternalTransportLane::Request,
            reason: "admission lease mismatch".into(),
        },
        "provider-a",
    );
    let terminal = terminalize_provider_failure(failure, None);
    assert_eq!(
        terminal.terminal_projection.as_ref().map(|p| p.status),
        Some(598)
    );
    assert!(terminal.terminal_disposition.is_none());
}

#[test]
fn internal_transport_runtime_failure_executes_sdk_error_02_to_06() {
    for (lane, source_stage, sdk_source_stage, expected_status) in [
        (
            routecodex_v3_provider_responses::V3ProviderInternalTransportLane::Request,
            "V3ProviderReqOutbound09TransportRequest",
            "V3Transport13ResponsesHttpRequest",
            598,
        ),
        (
            routecodex_v3_provider_responses::V3ProviderInternalTransportLane::Response,
            "V3ProviderRespInbound01Raw",
            "V3ProviderResp14Raw",
            599,
        ),
    ] {
        let failure = provider_runtime_failure(
            V3ProviderError::InternalTransport {
                request_id: format!("req-internal-{expected_status}"),
                provider_id: "provider-a".to_string(),
                lane,
                reason: format!("internal transport lane {expected_status}"),
            },
            "provider-a",
        );
        assert_eq!(failure.status, expected_status);
        assert_eq!(failure.source_stage, source_stage);
        assert_eq!(failure.provider_status, None);
        assert!(failure.terminal_disposition.is_none());
        assert!(failure.error_operator_fault.is_none());
        let projection = failure
            .terminal_projection
            .expect("InternalTransport must retain the SDK Error06 projection");
        assert_eq!(projection.status, expected_status);
        assert_eq!(projection.chain, V3_ERROR_CHAIN_NODE_IDS);
        assert_eq!(
            projection.diagnostic_source.source_kind,
            V3ErrorSourceKind::RuntimeFailure
        );
        assert_eq!(projection.diagnostic_source.source_stage, sdk_source_stage);
        assert_eq!(
            projection.diagnostic_source.code,
            "provider_internal_transport_error"
        );
        assert_eq!(projection.error_class, "runtime_failure");
        assert_eq!(
            failure.client_response["error"]["message"],
            projection.error_detail
        );
    }
}

fn observe_one(
    protocol: V3HubEntryProtocol,
    data: &str,
    observation: &V3RuntimeStreamObservation,
) -> Result<(), String> {
    let mut decoder = SseIncrementalDecoder::new(SseTransportLimits::default());
    let chunk = format!("data: {data}\n\n");
    observe_relay_client_sse_usage_chunk(chunk.as_bytes(), protocol, &mut decoder, observation)
}

#[test]
fn relay_client_observation_uses_responses_typed_tree() {
    let observation = V3RuntimeStreamObservation::default();
    observe_one(
        V3HubEntryProtocol::Responses,
        r#"{"type":"response.output_text.delta","response_id":"resp_1","item_id":"msg_1","output_index":0,"content_index":0,"delta":"hello"}"#,
        &observation,
    )
    .unwrap();
    assert_eq!(
        observation.snapshot().unwrap().typed_object_types,
        vec!["responses:response.output_text.delta"]
    );
}

#[test]
fn relay_client_observation_uses_chat_typed_tree() {
    let observation = V3RuntimeStreamObservation::default();
    observe_one(
        V3HubEntryProtocol::OpenAiChat,
        r#"{"object":"chat.completion.chunk","id":"chat_1","choices":[{"index":0,"delta":{"content":"hello"},"finish_reason":null}]}"#,
        &observation,
    )
    .unwrap();
    assert_eq!(
        observation.snapshot().unwrap().typed_object_types,
        vec!["openai_chat:chat.completion.chunk"]
    );
}

#[test]
fn relay_stream_observation_retains_provider_raw_sse_side_channel() {
    let observation = V3RuntimeStreamObservation::default();
    observation
        .record_provider_raw_sse_chunk(b"event: response.output_text.delta\n\n")
        .unwrap();
    let snapshot = observation.snapshot().unwrap();
    assert_eq!(
        snapshot.provider_raw_sse,
        "event: response.output_text.delta\n\n"
    );
}

#[test]
fn relay_client_observation_rejects_malformed_typed_payload() {
    let observation = V3RuntimeStreamObservation::default();
    let error =
        observe_one(V3HubEntryProtocol::Responses, "not-json", &observation).unwrap_err();
    assert!(error.contains("not valid JSON"));
}

#[tokio::test]
async fn relay_client_observation_exports_unterminated_frame_at_eof() {
    let observation = V3RuntimeStreamObservation::default();
    let source = futures_util::stream::iter(vec![Ok(b"data: {".to_vec())]);
    let mut wrapped = wrap_v3_relay_client_sse_usage_observation(
        source,
        V3HubEntryProtocol::Responses,
        observation,
    );
    assert!(wrapped.next().await.unwrap().is_ok());
    let error = wrapped.next().await.unwrap().unwrap_err();
    assert!(error.contains("final frame delimiter"));
    assert!(wrapped.next().await.is_none());
}

#[test]
fn terminalizer_retains_full_http_witness_with_and_without_sdk_fault() {
    for status in [200, 429] {
        let witness = routecodex_v3_error::V3ExternalHttpWitness::new(
            status,
            vec![("x-provider-trace".to_string(), b"trace-a".to_vec())],
            b"provider-private-body".to_vec(),
        );
        for sdk_fault in [false, true] {
            let mut failure = provider_runtime_failure(
                V3ProviderError::Transport {
                    request_id: "req-terminal-witness".to_string(),
                    provider_id: "provider-a".to_string(),
                    reason: "residence budget exhausted".to_string(),
                },
                "provider-a",
            );
            if sdk_fault {
                let source = routecodex_v3_error::build_v3_error_01_source_raised(
                    V3ErrorSourceKind::ProviderFailure,
                    failure.source_stage,
                    "provider_error",
                    "residence budget exhausted",
                );
                failure = provider_operator_fault_failure(
                    crate::provider_failure_runtime_policy::finish_v3_relay_error_projection(
                        source,
                        Ok(None),
                    )
                    .expect_err("missing Error06 is a typed SDK fault"),
                );
            }
            let terminal = terminalize_provider_failure(failure, Some(witness.clone()));
            let expected = routecodex_v3_error::V3ProviderTerminalDisposition::ExternalHttp(
                witness.clone(),
            );
            assert_eq!(terminal.terminal_disposition, Some(expected));
            if sdk_fault {
                assert!(terminal.terminal_projection.is_none());
                assert!(terminal.error_operator_fault.is_some());
            } else {
                assert_eq!(terminal.terminal_projection.unwrap().status, 502);
                assert!(terminal.error_operator_fault.is_none());
            }
        }
    }
}

#[test]
fn terminalizer_preserves_upstream_http_link_in_error01_source() {
    let failure = provider_http_failure(
        429,
        br#"{"error":{"code":"rate_limit_error","message":"slow down"}}"#,
        "provider-a",
    );
    let terminal = terminalize_provider_failure(failure, None);
    let projection = terminal
        .terminal_projection
        .expect("terminalized provider failure must carry Error06 projection");
    let external = projection
        .diagnostic_source
        .external_error
        .expect("a real provider HTTP status must stay linked in Error01");
    assert_eq!(
        external.kind,
        routecodex_v3_error::V3ExternalErrorKind::Provider
    );
    assert_eq!(external.status, Some(429));
    assert_eq!(
        external.code.as_deref(),
        Some("HTTP_429"),
        "the real upstream HTTP status owns the external link code; the body is evidence only",
    );
    assert_eq!(external.message.as_deref(), Some("slow down"));
}

#[test]
fn terminalizer_uses_real_http_status_after_internal_projection_status_changes() {
    for (status, body) in [
        (
            400,
            br#"{"error":{"code":"invalid_request_error","message":"bad input"}}"#.as_slice(),
        ),
        (
            429,
            br#"{"error":{"code":"rate_limit_error","message":"slow down"}}"#.as_slice(),
        ),
        (
            503,
            br#"{"error":{"code":"server_error","message":"unavailable"}}"#.as_slice(),
        ),
    ] {
        let mut failure = provider_http_failure(status, body, "provider-a");
        failure.status = 502;
        let witness =
            routecodex_v3_error::V3ExternalHttpWitness::new(status, vec![], body.to_vec());

        let terminal = terminalize_provider_failure(failure, Some(witness.clone()));
        assert_eq!(
            terminal.terminal_disposition,
            Some(
                routecodex_v3_error::V3ProviderTerminalDisposition::ProjectExternalHttp(
                    witness
                )
            )
        );
        let projection = terminal
            .terminal_projection
            .expect("raw Relay terminalization must retain Error06 projection");
        assert_eq!(
            projection.diagnostic_source.code,
            format!("provider_http_{status}")
        );
        let external = projection
            .diagnostic_source
            .external_error
            .expect("real upstream HTTP status must stay linked in Error01");
        assert_eq!(external.status, Some(status));
        assert_eq!(
            external.code.as_deref(),
            Some(format!("HTTP_{status}").as_str())
        );
    }
}

#[test]
fn terminalized_provider_failure_has_no_fabricated_provider_scope() {
    let failure = provider_runtime_failure(
        V3ProviderError::Transport {
            request_id: "req-terminalized-scope".to_string(),
            provider_id: "provider-a".to_string(),
            reason: "provider SSE attempt exceeded the request residence deadline".to_string(),
        },
        "provider-a",
    );
    let projection = terminalize_provider_failure(failure, None)
        .terminal_projection
        .expect("terminalized provider failure must carry Error06 projection");
    assert!(projection.health_action.is_none());
    assert!(!serde_json::to_string(&projection)
        .unwrap()
        .contains("\"provider_id\":\"none\""));
}
