use super::super::error_decision::ErrorStage;
use crate::operation_runner::OperationRunnerError;
use routecodex_v3_error::{
    build_v3_error_01_source_raised, build_v3_error_01_source_raised_external,
    build_v3_error_01_source_raised_internal, build_v3_relay_client_frame_store_source,
    V3AttemptStoreError, V3Error01SourceRaised, V3ErrorSourceKind, V3ExternalErrorLink,
    V3InternalErrorCode,
};
use serde_json::Value;

pub(crate) enum V3Err01SourceInput {
    Plain,
    Internal(V3InternalErrorCode),
    ClientFrameStore(V3AttemptStoreError),
    External(V3ExternalErrorLink),
}

pub(crate) fn run_v3_err01_source_raised_operator(
    source_kind: V3ErrorSourceKind,
    source_stage: &'static str,
    code: impl Into<String>,
    message: impl Into<String>,
    source_input: V3Err01SourceInput,
) -> Result<(Value, V3Error01SourceRaised), OperationRunnerError> {
    let code = code.into();
    let message = message.into();
    let origin = serde_json::json!({
        "source_kind": source_kind,
        "source_stage": source_stage,
    });
    ErrorStage::Source.run(origin, move |_| {
        #[cfg(test)]
        super::ERR01_EXECUTIONS.with(|count| count.set(count.get() + 1));
        let typed_output = match source_input {
            V3Err01SourceInput::Plain => {
                build_v3_error_01_source_raised(source_kind, source_stage, code, message)
            }
            V3Err01SourceInput::Internal(internal_code) => {
                build_v3_error_01_source_raised_internal(
                    source_kind,
                    source_stage,
                    code,
                    message,
                    internal_code,
                )
            }
            V3Err01SourceInput::ClientFrameStore(cause) => {
                build_v3_relay_client_frame_store_source(cause)
            }
            V3Err01SourceInput::External(external_error) => {
                build_v3_error_01_source_raised_external(
                    source_kind,
                    source_stage,
                    code,
                    message,
                    external_error,
                )
            }
        };
        let payload = serde_json::to_value(&typed_output).map_err(|error| {
            OperationRunnerError::new(format!("serialize Err01 source raised: {error}"))
        })?;
        Ok((payload, typed_output))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use routecodex_v3_error::{V3ExternalErrorKind, V3InternalErrorLane};

    #[test]
    fn plain_source_raising_uses_raw_parameters_at_canonical_sdk_entry() {
        let (payload, source) = run_v3_err01_source_raised_operator(
            V3ErrorSourceKind::ProviderFailure,
            "V3ProviderResp14Raw",
            "provider_http_502",
            "upstream returned a bad gateway",
            V3Err01SourceInput::Plain,
        )
        .expect("plain Err01 must execute through the canonical Error graph");

        assert_eq!(payload["source_kind"], "provider_failure");
        assert_eq!(payload["source_stage"], "V3ProviderResp14Raw");
        assert_eq!(payload["code"], "provider_http_502");
        assert_eq!(payload["message"], "upstream returned a bad gateway");
        assert!(payload.get("internal_error").is_none());
        assert!(payload.get("external_error").is_none());
        assert_eq!(source.source_kind, V3ErrorSourceKind::ProviderFailure);
        assert_eq!(source.source_stage, "V3ProviderResp14Raw");
        assert_eq!(source.code, "provider_http_502");
        assert_eq!(source.message, "upstream returned a bad gateway");
        assert!(source.internal_error.is_none());
        assert!(source.external_error.is_none());
    }

    #[test]
    fn external_source_raising_preserves_http_linkage() {
        let external_error = V3ExternalErrorLink {
            kind: V3ExternalErrorKind::Provider,
            status: Some(429),
            code: Some("rate_limit_exceeded".to_string()),
            provider_id: Some("provider-a".to_string()),
            upstream_request_id: Some("upstream-request-01".to_string()),
            message: Some("retry later".to_string()),
        };
        let (payload, source) = run_v3_err01_source_raised_operator(
            V3ErrorSourceKind::ProviderFailure,
            "V3ProviderResp14Raw",
            "provider_http_429",
            "upstream rate limit",
            V3Err01SourceInput::External(external_error.clone()),
        )
        .expect("external Err01 must execute through the canonical Error graph");

        assert_eq!(source.external_error, Some(Box::new(external_error)));
        assert_eq!(payload["external_error"]["status"], 429);
        assert_eq!(
            payload["external_error"]["upstream_request_id"],
            "upstream-request-01"
        );
    }

    #[test]
    fn internal_source_raising_preserves_existing_internal_envelope() {
        let (payload, source) = run_v3_err01_source_raised_operator(
            V3ErrorSourceKind::RuntimeFailure,
            "V3Provider12ResponsesWirePayload",
            "provider_wire_projection_failed",
            "wire projection failed",
            V3Err01SourceInput::Internal(V3InternalErrorCode::V3Provider12ResponsesWirePayload),
        )
        .expect("internal Err01 must execute through the canonical Error graph");

        let internal = source
            .internal_error
            .as_ref()
            .expect("internal constructor must attach an envelope");
        assert_eq!(internal.internal_code, "500-150");
        assert_eq!(internal.lane, V3InternalErrorLane::Request);
        assert_eq!(internal.node_id, "V3Provider12ResponsesWirePayload");
        assert_eq!(internal.stage, "V3Provider12ResponsesWirePayload");
        assert_eq!(payload["internal_error"]["internal_code"], "500-150");
    }

    #[test]
    fn raw_source_parameters_change_actual_sdk_output() {
        let (first_payload, first_source) = run_v3_err01_source_raised_operator(
            V3ErrorSourceKind::InvalidRequest,
            "V3Server03HttpRequestRaw",
            "malformed_json",
            "first detail",
            V3Err01SourceInput::Plain,
        )
        .unwrap();
        let (second_payload, second_source) = run_v3_err01_source_raised_operator(
            V3ErrorSourceKind::PendingEndpoint,
            "V3Server03HttpRequestRaw",
            "endpoint_not_enabled",
            "second detail",
            V3Err01SourceInput::Plain,
        )
        .unwrap();

        assert_ne!(first_payload, second_payload);
        assert_eq!(first_source.code, "malformed_json");
        assert_eq!(first_payload["message"], "first detail");
        assert_eq!(
            second_source.source_kind,
            V3ErrorSourceKind::PendingEndpoint
        );
        assert_eq!(second_payload["source_kind"], "pending_endpoint");
        assert_eq!(second_payload["code"], "endpoint_not_enabled");
        assert_eq!(second_payload["message"], "second detail");
    }
}
