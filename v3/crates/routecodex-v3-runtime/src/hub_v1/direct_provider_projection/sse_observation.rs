use routecodex_v3_error::{V3ErrorSourceKind, V3ExternalErrorKind, V3ExternalErrorLink, V3InternalErrorCode};
use routecodex_v3_provider_responses::V3ProviderError;
use routecodex_v3_sse::SseTransportError;

use super::stream_idle_budget::{V3DirectSourceError, direct_external_error, direct_internal_error, direct_plain_error};

/// Build the standard provider external-error link used by Direct transport
/// admission and SSE projection. Keeping one constructor prevents the code,
/// status and provider identity from drifting across error lanes.
pub(crate) fn provider_error_link(provider_id: &str, status: Option<u16>, code: &str, message: String, upstream_request_id: Option<String>) -> V3ExternalErrorLink {
    V3ExternalErrorLink { kind: V3ExternalErrorKind::Provider, status, code: Some(code.to_owned()), provider_id: Some(provider_id.to_owned()), upstream_request_id, message: Some(message) }
}

pub(crate) fn build_v3_provider_sse_json_error(provider_id: &str, code: &str, message: String) -> V3DirectSourceError {
    direct_external_error(V3ErrorSourceKind::ProviderFailure, "V3ProviderResp14Raw", code, message.clone(), provider_error_link(provider_id, None, code, message, None))
}

pub(crate) fn provider_body_source(error: V3ProviderError) -> V3DirectSourceError {
    let message = error.to_string();
    // The external link code must carry the same error identity as the Error01
    // source code, so both come from the one provider-failure mapping table.
    let external_code = crate::provider_failure_mapping::source_code_for_external_provider_error(&error);
    match error {
        V3ProviderError::ClientDisconnect { provider_id, .. } => {
            direct_plain_error(V3ErrorSourceKind::ClientDisconnect, "V3ProviderResp14Raw", "client_disconnect", format!("client disconnected while reading provider {provider_id} response"))
        }
        V3ProviderError::ResponseBody { provider_id, reason, .. } => direct_external_error(
            V3ErrorSourceKind::ProviderFailure,
            "V3ProviderResp14Raw",
            "provider_response_body_error",
            message,
            provider_error_link(&provider_id, None, &external_code, reason, None),
        ),
        V3ProviderError::MalformedSse { provider_id, reason, .. } => direct_external_error(
            V3ErrorSourceKind::ProviderFailure,
            "V3ProviderResp14Raw",
            "provider_malformed_sse",
            message,
            provider_error_link(&provider_id, None, "PROVIDER_MALFORMED_SSE", reason, None),
        ),
        V3ProviderError::InternalTransport { lane, .. } => {
            use routecodex_v3_provider_responses::V3ProviderInternalTransportLane::{Request, Response};
            match lane {
                Request => direct_internal_error(
                    V3ErrorSourceKind::RuntimeFailure,
                    "V3Transport13ResponsesHttpRequest",
                    "provider_internal_transport_error",
                    message,
                    V3InternalErrorCode::V3Transport13ResponsesHttpRequest,
                ),
                Response => direct_internal_error(V3ErrorSourceKind::RuntimeFailure, "V3ProviderResp14Raw", "provider_internal_transport_error", message, V3InternalErrorCode::V3ProviderResp14Raw),
            }
        }
        _ => direct_plain_error(V3ErrorSourceKind::ProviderFailure, "V3ProviderResp14Raw", "provider_response_body_error", message),
    }
}

pub(crate) fn sse_transport_source(provider_id: &str, error: SseTransportError) -> V3DirectSourceError {
    let message = error.to_string();
    direct_external_error(
        V3ErrorSourceKind::ProviderFailure,
        "V3ProviderResp14Raw",
        "provider_response_sse_invalid",
        message.clone(),
        provider_error_link(provider_id, None, "PROVIDER_RESPONSE_SSE_INVALID", message, None),
    )
}
