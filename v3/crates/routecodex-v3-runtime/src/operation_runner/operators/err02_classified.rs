use super::super::error_decision::ErrorStage;
use crate::operation_runner::OperationRunnerError;
use routecodex_v3_error::{
    build_v3_error_02_classified_from_v3_error_01,
    build_v3_error_02_classified_from_v3_error_01_with_provider_global_policy,
    V3Error01SourceRaised, V3Error02Classified,
};
use serde_json::Value;

pub(crate) fn run_v3_err02_classified_operator(
    source_projection: Value,
    source: V3Error01SourceRaised,
    provider_global_policy: Option<(Option<u64>, String)>,
) -> Result<(Value, V3Error02Classified), OperationRunnerError> {
    ErrorStage::Classify.run(source_projection, move |_| {
        if source.source_kind == routecodex_v3_error::V3ErrorSourceKind::ProviderFailure
            && source.internal_error.is_some()
        {
            return Err(OperationRunnerError::new(
                "ProviderFailure cannot carry a RouteCodex internal error code",
            ));
        }
        let typed_output = match provider_global_policy {
            Some((cooldown_ms, semantic_signature)) => {
                build_v3_error_02_classified_from_v3_error_01_with_provider_global_policy(
                    source,
                    cooldown_ms,
                    semantic_signature,
                )
            }
            None => build_v3_error_02_classified_from_v3_error_01(source),
        };
        let payload = serde_json::to_value(&typed_output).map_err(|error| {
            OperationRunnerError::new(format!("serialize Err02 classified: {error}"))
        })?;
        Ok((payload, typed_output))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::operation_runner::operators::err01_source_raised::{
        run_v3_err01_source_raised_operator, V3Err01SourceInput,
    };
    use routecodex_v3_error::{
        V3ErrorSourceKind, V3ExternalErrorKind, V3ExternalErrorLink, V3InternalErrorCode,
    };

    #[test]
    fn provider_classification_preserves_original_chain_and_global_policy() {
        let external_error = V3ExternalErrorLink {
            kind: V3ExternalErrorKind::Provider,
            status: Some(429),
            code: Some("rate_limit_exceeded".to_string()),
            provider_id: Some("provider-a".to_string()),
            upstream_request_id: Some("upstream-request-02".to_string()),
            message: Some("retry later".to_string()),
        };
        let (source_projection, source) = run_v3_err01_source_raised_operator(
            V3ErrorSourceKind::ProviderFailure,
            "V3ProviderResp14Raw",
            "provider_http_429",
            "upstream rate limit",
            V3Err01SourceInput::External(external_error),
        )
        .expect("Err01 must produce the provider source");
        let (payload, classified) = run_v3_err02_classified_operator(
            source_projection,
            source,
            Some((Some(5_000), "recoverable_upstream:429".to_string())),
        )
        .expect("Err02 must execute the global policy builder");

        assert_eq!(payload["source"]["source_kind"], "provider_failure");
        assert_eq!(payload["source"]["external_error"]["status"], 429);
        assert_eq!(classified.source.code, "provider_http_429");
        assert_eq!(
            classified
                .source
                .external_error
                .as_ref()
                .and_then(|external| external.status),
            Some(429)
        );
        assert_eq!(classified.class, "provider_failure");
        assert_eq!(
            classified.terminal_state,
            "non_terminal_if_candidates_remain"
        );
        assert_eq!(classified.provider_global_cooldown_ms, Some(5_000));
        assert_eq!(
            classified.provider_global_semantic_signature.as_deref(),
            Some("recoverable_upstream:429")
        );
        assert_eq!(payload["provider_global_cooldown_ms"], 5_000);
        assert_eq!(
            payload["provider_global_semantic_signature"],
            "recoverable_upstream:429"
        );
    }

    #[test]
    fn non_provider_classification_is_distinct_and_retains_internal_source() {
        let (source_projection, source) = run_v3_err01_source_raised_operator(
            V3ErrorSourceKind::RuntimeFailure,
            "V3Provider12ResponsesWirePayload",
            "provider_wire_projection_failed",
            "wire projection failed",
            V3Err01SourceInput::Internal(V3InternalErrorCode::V3Provider12ResponsesWirePayload),
        )
        .expect("Err01 must produce the runtime source");
        let (payload, classified) =
            run_v3_err02_classified_operator(source_projection, source, None)
                .expect("Err02 must execute the base classification builder");

        assert_eq!(payload["source"]["source_kind"], "runtime_failure");
        assert_eq!(
            payload["source"]["internal_error"]["internal_code"],
            "500-150"
        );
        assert_eq!(classified.class, "runtime_failure");
        assert_eq!(
            classified.terminal_state,
            "non_terminal_if_candidates_remain"
        );
        assert_ne!(classified.class, "provider_failure");
        assert_eq!(
            classified
                .source
                .internal_error
                .as_ref()
                .map(|internal| internal.internal_code),
            Some("500-150")
        );
        assert!(classified.provider_global_cooldown_ms.is_none());
        assert!(classified.provider_global_semantic_signature.is_none());
        assert!(payload.get("provider_global_cooldown_ms").is_none());
        assert!(payload.get("provider_global_semantic_signature").is_none());
    }

    #[test]
    fn provider_global_policy_keeps_optional_cooldown_without_admission_checks() {
        let (source_projection, source) = run_v3_err01_source_raised_operator(
            V3ErrorSourceKind::ProviderFailure,
            "V3ProviderResp14Raw",
            "provider_http_503",
            "upstream unavailable",
            V3Err01SourceInput::Plain,
        )
        .expect("Err01 must produce the provider source");
        let (payload, classified) = run_v3_err02_classified_operator(
            source_projection,
            source,
            Some((None, "recoverable_upstream:503".to_string())),
        )
        .expect("optional provider global cooldown must use the actual policy builder");

        assert!(classified.provider_global_cooldown_ms.is_none());
        assert_eq!(
            classified.provider_global_semantic_signature.as_deref(),
            Some("recoverable_upstream:503")
        );
        assert!(payload.get("provider_global_cooldown_ms").is_none());
        assert_eq!(
            payload["provider_global_semantic_signature"],
            "recoverable_upstream:503"
        );
    }
}
