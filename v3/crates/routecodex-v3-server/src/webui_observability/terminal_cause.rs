use routecodex_v3_error::{V3Error01SourceRaised, V3ErrorSourceKind, V3ExternalErrorKind};
use serde::{Deserialize, Serialize};

/// Root cause of a provider terminal, separate from the client-facing error
/// body. Observability can distinguish interruption, empty response, upstream
/// rejection, and candidate exhaustion even when Error06 projects the generic
/// `network_error` body.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum V3ProviderTerminalCause {
    UpstreamInterrupted,
    UpstreamEmptyResponse,
    UpstreamResponseInvalid,
    UpstreamRateLimited,
    UpstreamHttpFailure,
    UpstreamBusinessFailure,
    CandidatesExhausted,
    UpstreamFailure,
    Other,
}

const CAUSE_BY_CODE: &[(&str, V3ProviderTerminalCause)] = {
    use V3ProviderTerminalCause::*;
    &[
        ("provider_transport_error", UpstreamInterrupted),
        ("provider_response_empty", UpstreamEmptyResponse),
        ("provider_response_body_error", UpstreamResponseInvalid),
        (
            "provider_response_sse_event_invalid",
            UpstreamResponseInvalid,
        ),
        ("provider_malformed_sse", UpstreamResponseInvalid),
        ("provider_response_json_invalid", UpstreamResponseInvalid),
        (
            "provider_response_event_codec_failure",
            UpstreamResponseInvalid,
        ),
        ("rate_limit_error", UpstreamRateLimited),
        ("gateway_concurrency_limit", UpstreamRateLimited),
        ("selected_target_exhausted", CandidatesExhausted),
    ]
};

pub(crate) fn provider_terminal_cause(source: &V3Error01SourceRaised) -> V3ProviderTerminalCause {
    use V3ProviderTerminalCause::*;
    if let Some(cause) =
        routecodex_v3_config::table_fsm::select(CAUSE_BY_CODE, |&(code, _)| code == source.code)
            .map(|&(_, cause)| cause)
    {
        return cause;
    }
    let external = source.external_error.as_deref();
    if external.is_some_and(|link| link.kind == V3ExternalErrorKind::Transport) {
        return UpstreamInterrupted;
    }
    if external.is_some_and(|link| link.provider_http_status() == Some(429)) {
        return UpstreamRateLimited;
    }
    if external.is_some_and(|link| {
        link.provider_http_status()
            .is_some_and(|status| (400..=599).contains(&status))
    }) {
        return UpstreamHttpFailure;
    }
    if external.is_some_and(|link| link.kind == V3ExternalErrorKind::ProviderApplicationEvent) {
        return UpstreamBusinessFailure;
    }
    match source.source_kind {
        V3ErrorSourceKind::TargetPoolExhausted => CandidatesExhausted,
        V3ErrorSourceKind::ProviderFailure => UpstreamFailure,
        _ => Other,
    }
}

/// True when a terminal source names a provider-origin cause that must stay
/// observable even if an active-key normalization stored it as RuntimeFailure.
pub(crate) fn provider_terminal_source_is_observable(source: &V3Error01SourceRaised) -> bool {
    matches!(
        source.source_kind,
        V3ErrorSourceKind::ProviderFailure | V3ErrorSourceKind::TargetPoolExhausted
    ) || (source.source_kind == V3ErrorSourceKind::RuntimeFailure
        && !matches!(
            provider_terminal_cause(source),
            V3ProviderTerminalCause::Other | V3ProviderTerminalCause::UpstreamFailure
        ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use routecodex_v3_error::build_v3_error_01_source_raised;

    #[test]
    fn bug0048_terminal_cause_distinguishes_interruption_empty_and_exhaustion() {
        let cause = |kind, code| {
            provider_terminal_cause(&build_v3_error_01_source_raised(
                kind,
                "V3ProviderRespInbound01Raw",
                code,
                "controlled detail",
            ))
        };
        assert_eq!(
            cause(
                V3ErrorSourceKind::ProviderFailure,
                "provider_transport_error"
            ),
            V3ProviderTerminalCause::UpstreamInterrupted
        );
        assert_eq!(
            cause(
                V3ErrorSourceKind::ProviderFailure,
                "provider_response_empty"
            ),
            V3ProviderTerminalCause::UpstreamEmptyResponse
        );
        assert_eq!(
            cause(
                V3ErrorSourceKind::ProviderFailure,
                "provider_response_body_error"
            ),
            V3ProviderTerminalCause::UpstreamResponseInvalid
        );
        assert_eq!(
            cause(V3ErrorSourceKind::ProviderFailure, "rate_limit_error"),
            V3ProviderTerminalCause::UpstreamRateLimited
        );
        assert_eq!(
            cause(
                V3ErrorSourceKind::TargetPoolExhausted,
                "selected_target_exhausted"
            ),
            V3ProviderTerminalCause::CandidatesExhausted
        );
        let normalized_empty = build_v3_error_01_source_raised(
            V3ErrorSourceKind::RuntimeFailure,
            "V3ProviderRespInbound01Raw",
            "provider_response_empty",
            "controlled empty response",
        );
        assert!(provider_terminal_source_is_observable(&normalized_empty));
        assert_eq!(
            provider_terminal_cause(&normalized_empty),
            V3ProviderTerminalCause::UpstreamEmptyResponse
        );
    }
}
