//! Provider failure classification and source-code mapping owner.
//!
//! This top-level module keeps the pure mapping circuit and the provider-error
//! fact extraction independent from `hooks` so protocol observations can map
//! provider failures without forming a `shared_parts <-> hooks` dependency cycle.

mod provider_failure_chip;

pub(crate) use self::provider_failure_chip::provider_failure_mapping_chain_descriptor;
use self::provider_failure_chip::{
    ProviderFailureClass, ProviderFailureFacts, ProviderFailureMappedPlan as FailurePlan,
};
pub(crate) use self::provider_failure_chip::{
    ProviderFailureMappedPlan, ProviderFailurePlannedAttachment,
};
use routecodex_v3_provider_responses::{V3ProviderError, V3ProviderResponseHeader};

fn extract_provider_failure_facts(
    stage: &'static str,
    error: &V3ProviderError,
) -> ProviderFailureFacts {
    use routecodex_v3_provider_responses::V3ProviderInternalTransportLane as Lane;
    use ProviderFailureClass as C;
    let msg = error.to_string();
    match error {
        V3ProviderError::InvalidWireBody { .. }
        | V3ProviderError::InvalidStreamIntent { .. }
        | V3ProviderError::InvalidDataImage { .. }
        | V3ProviderError::NamespaceToolFlattenFailed { .. }
        | V3ProviderError::FunctionToolShapeFailed { .. } => {
            ProviderFailureFacts::local(stage, C::InvalidRequestPayload, msg, None)
        }
        V3ProviderError::ProviderModelBindingMismatch { provider_id, .. } => {
            ProviderFailureFacts::local(
                stage,
                C::ModelBindingMismatch,
                msg,
                Some(provider_id.clone()),
            )
        }
        V3ProviderError::InvalidBaseUrl { provider_id, .. }
        | V3ProviderError::MissingAuthSecret { provider_id, .. }
        | V3ProviderError::AuthSecretRead { provider_id, .. }
        | V3ProviderError::OAuthCredential { provider_id, .. } => ProviderFailureFacts::local(
            stage,
            C::LocalRuntimeConfigOrAuth,
            msg,
            Some(provider_id.clone()),
        ),
        V3ProviderError::NotSent { provider_id, .. } => {
            ProviderFailureFacts::local(stage, C::RequestNotSent, msg, Some(provider_id.clone()))
        }
        V3ProviderError::InternalTransport {
            provider_id, lane, ..
        } => {
            let class = match lane {
                Lane::Request => C::InternalTransportRequest,
                Lane::Response => C::InternalTransportResponse,
            };
            ProviderFailureFacts::local(stage, class, msg, Some(provider_id.clone()))
        }
        V3ProviderError::ConcurrencyBusy { provider_id, .. } => {
            ProviderFailureFacts::local(stage, C::ConcurrencyBusy, msg, Some(provider_id.clone()))
        }
        V3ProviderError::ClientDisconnect { provider_id, .. } => {
            ProviderFailureFacts::local(stage, C::ClientDisconnect, msg, Some(provider_id.clone()))
        }
        V3ProviderError::HttpStatus { response } => {
            let irrecoverable_http_code = response
                .body_read_failure
                .is_none()
                .then(|| {
                    serde_json::from_slice::<serde_json::Value>(&response.body)
                        .ok()
                        .and_then(|body| {
                            routecodex_v3_error::v3_irrecoverable_provider_http_body_code(&body)
                                .map(str::to_owned)
                        })
                })
                .flatten();
            let detail = format_v3_provider_http_error_message(response.status, &response.body);
            let mut facts = ProviderFailureFacts::external(
                stage,
                C::ExternalHttpStatus,
                msg,
                response.provider_id.clone(),
                detail,
            );
            facts.http_status = Some(response.status);
            facts.irrecoverable_http_code = irrecoverable_http_code;
            facts.upstream_request_id = upstream_request_id_from_headers(&response.headers);
            facts
        }
        V3ProviderError::Transport {
            provider_id,
            reason,
            ..
        } if routecodex_v3_error::is_v3_provider_empty_before_first_frame_reason(reason) => {
            ProviderFailureFacts::external(
                stage,
                C::ExternalEmptyBeforeFirstFrame,
                msg,
                provider_id.clone(),
                reason.clone(),
            )
        }
        V3ProviderError::Transport {
            provider_id,
            reason,
            ..
        }
        | V3ProviderError::WebSocketTransport {
            provider_id,
            reason,
            ..
        } => ProviderFailureFacts::external(
            stage,
            C::ExternalTransport,
            msg,
            provider_id.clone(),
            reason.clone(),
        ),
        V3ProviderError::ResponseBodyUnreadable {
            provider_id,
            headers,
            reason,
            ..
        } => {
            let mut facts = ProviderFailureFacts::external(
                stage,
                C::ExternalResponseBodyUnreadable,
                msg,
                provider_id.clone(),
                reason.clone(),
            );
            facts.upstream_request_id = upstream_request_id_from_headers(headers);
            facts
        }
        V3ProviderError::WebSocketProtocol {
            provider_id,
            reason,
            ..
        } => ProviderFailureFacts::external(
            stage,
            C::ExternalWebSocketProtocol,
            msg,
            provider_id.clone(),
            reason.clone(),
        ),
        V3ProviderError::WebSocketProviderEvent {
            provider_id,
            status,
            code,
            message,
            ..
        } => {
            let mut facts = ProviderFailureFacts::external(
                stage,
                C::ExternalWebSocketApplicationEvent,
                msg,
                provider_id.clone(),
                message.clone(),
            );
            facts.http_status = *status;
            facts.event_code = code.clone();
            facts
        }
        V3ProviderError::UnexpectedContentType {
            provider_id,
            expected,
            content_type,
            ..
        } => {
            let detail = format!("expected {expected} content-type, got {content_type:?}");
            ProviderFailureFacts::external(
                stage,
                C::ExternalUnexpectedContentType,
                msg,
                provider_id.clone(),
                detail,
            )
        }
        V3ProviderError::ResponseBody {
            provider_id,
            reason,
            ..
        } => ProviderFailureFacts::external(
            stage,
            C::ExternalResponseBody,
            msg,
            provider_id.clone(),
            reason.clone(),
        ),
        V3ProviderError::MalformedSse {
            provider_id,
            reason,
            ..
        } => ProviderFailureFacts::external(
            stage,
            C::ExternalMalformedSse,
            msg,
            provider_id.clone(),
            reason.clone(),
        ),
    }
}

pub(crate) fn run_provider_failure_mapping(
    caller_stage: &'static str,
    error: &V3ProviderError,
) -> ProviderFailureMappedPlan {
    let plan: FailurePlan = provider_failure_chip::run_provider_failure_mapping(
        extract_provider_failure_facts(caller_stage, error),
    );
    plan
}

pub(crate) fn source_code_for_external_provider_error(error: &V3ProviderError) -> String {
    run_provider_failure_mapping("V3ProviderResp14Raw", error).external_code
}

// @table:decisions object=UpstreamRequestIdHeaders module=runtime-hooks
const UPSTREAM_REQUEST_ID_HEADERS: &[(&str, bool)] = &[
    ("x-request-id", true),
    ("request-id", true),
    ("openai-request-id", true),
    ("x-openai-request-id", true),
];

fn upstream_request_id_from_headers(headers: &[V3ProviderResponseHeader]) -> Option<String> {
    headers
        .iter()
        .find(|header| {
            routecodex_v3_config::table_fsm::select(UPSTREAM_REQUEST_ID_HEADERS, |&(name, _)| {
                name == header.name.to_ascii_lowercase().as_str()
            })
            .is_some()
        })
        .and_then(|header| std::str::from_utf8(&header.value).ok())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToOwned::to_owned)
}

/// Format a provider HTTP >= 400 status with any upstream JSON/text error detail.
pub(crate) fn format_v3_provider_http_error_message(status: u16, body: &[u8]) -> String {
    let detail = serde_json::from_slice::<serde_json::Value>(body)
        .ok()
        .and_then(|value| {
            value
                .pointer("/error/message")
                .and_then(serde_json::Value::as_str)
                .or_else(|| {
                    value
                        .pointer("/message")
                        .and_then(serde_json::Value::as_str)
                })
                .or_else(|| value.pointer("/error").and_then(serde_json::Value::as_str))
                .map(str::trim)
                .filter(|text| !text.is_empty())
                .map(ToString::to_string)
        })
        .or_else(|| {
            let text = String::from_utf8_lossy(body);
            let trimmed = text.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_string())
        })
        .map(|text| text.chars().take(512).collect::<String>());
    match detail {
        Some(detail) => format!("provider returned HTTP {status}: {detail}"),
        None => format!("provider returned HTTP {status}"),
    }
}
