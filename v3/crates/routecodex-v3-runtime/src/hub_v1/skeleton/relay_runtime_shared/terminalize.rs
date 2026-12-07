//! provider 失败终态化：Error01 source -> Error06 投影与 terminal disposition。

use super::provider_failure::{
    failure_error_type, provider_failure_message, V3RelayProviderFailure,
};
use routecodex_v3_error::{
    V3ErrorActionScope, V3ErrorHandlingCenter, V3ErrorSourceKind, V3ExternalErrorKind,
    V3ExternalErrorLink,
};
use serde_json::json;

/// 外部分类只由「真实上游 HTTP status」派生：source code 用
/// `provider_http_{status}`，external link code 用 `HTTP_{status}`。响应体
/// 类型继续只作为 policy/health 与 typed diagnostics 证据。
fn failure_external_classification(
    failure: &V3RelayProviderFailure,
) -> (Option<String>, Option<String>) {
    if let Some(status) = failure.provider_status {
        return (
            Some(format!("provider_http_{status}")),
            Some(format!("HTTP_{status}")),
        );
    }
    let code = failure_error_type(failure);
    (code.clone(), code)
}
/// Provider failure that consumed the request residence budget must still be
/// projected through the typed Error01-06 chain before the relay loop exits.
pub fn terminalize_provider_failure_with_source(
    mut failure: V3RelayProviderFailure,
    source: Option<routecodex_v3_error::V3Error01SourceRaised>,
    last_external_http: Option<routecodex_v3_error::V3ExternalHttpWitness>,
) -> V3RelayProviderFailure {
    let Some(source) = source else {
        return terminalize_provider_failure(failure, last_external_http);
    };
    if failure.terminal_projection.is_some() {
        return failure;
    }
    if failure.error_operator_fault.is_some() {
        failure.terminal_disposition = Some(
            crate::provider_failure_runtime_policy::sdk_fault_terminal_evidence(
                failure.terminal_disposition.take(),
                last_external_http,
            ),
        );
        return failure;
    }
    failure.client_response = json!({
        "error": {
            "code": source.code.clone(),
            "message": source.message.clone(),
        }
    });
    match crate::provider_failure_runtime_policy::project_v3_relay_error_source(
        source.clone(),
        V3ErrorActionScope::None,
        0,
        None,
    ) {
        Ok(projected) => {
            failure.terminal_projection = Some(projected);
            failure.terminal_disposition.get_or_insert_with(|| {
                V3ErrorHandlingCenter::provider_terminal_disposition_for_source(
                    &source,
                    true,
                    last_external_http,
                )
            });
        }
        Err(fault) => {
            failure.error_operator_fault = Some(fault);
            failure.terminal_disposition = Some(
                crate::provider_failure_runtime_policy::sdk_fault_terminal_evidence(
                    failure.terminal_disposition.take(),
                    last_external_http,
                ),
            );
        }
    }
    failure
}

pub fn terminalize_provider_failure(
    mut failure: V3RelayProviderFailure,
    last_external_http: Option<routecodex_v3_error::V3ExternalHttpWitness>,
) -> V3RelayProviderFailure {
    if failure.terminal_projection.is_some() {
        return failure;
    }
    if failure.error_operator_fault.is_some() {
        failure.terminal_disposition = Some(
            crate::provider_failure_runtime_policy::sdk_fault_terminal_evidence(
                failure.terminal_disposition.take(),
                last_external_http,
            ),
        );
        return failure;
    }
    let (external_code, external_link_code) = failure_external_classification(&failure);
    let source = crate::shared_parts::direct_source_error(
        V3ErrorSourceKind::ProviderFailure,
        failure.source_stage,
        external_code.as_deref().unwrap_or("provider_error"),
        provider_failure_message(&failure),
        match failure.provider_status {
            Some(status) => {
                crate::operation_runner::V3Err01SourceInput::External(V3ExternalErrorLink {
                    kind: V3ExternalErrorKind::Provider,
                    status: Some(status),
                    code: external_link_code,
                    provider_id: None,
                    upstream_request_id: None,
                    message: Some(provider_failure_message(&failure)),
                })
            }
            None => crate::operation_runner::V3Err01SourceInput::Plain,
        },
    );
    let source = match source {
        Ok(source) => source,
        Err(fault) => {
            failure.error_operator_fault = Some(fault);
            failure.terminal_disposition = Some(
                crate::provider_failure_runtime_policy::sdk_fault_terminal_evidence(
                    failure.terminal_disposition.take(),
                    last_external_http,
                ),
            );
            return failure;
        }
    };
    match crate::provider_failure_runtime_policy::project_v3_relay_error_source(
        source.clone(),
        V3ErrorActionScope::None,
        0,
        None,
    ) {
        Ok(projected) => {
            failure.terminal_projection = Some(projected);
            failure.terminal_disposition.get_or_insert_with(|| {
                V3ErrorHandlingCenter::provider_terminal_disposition_for_source(
                    &source,
                    true,
                    last_external_http,
                )
            });
        }
        Err(fault) => {
            failure.error_operator_fault = Some(fault);
            failure.terminal_disposition = Some(
                crate::provider_failure_runtime_policy::sdk_fault_terminal_evidence(
                    failure.terminal_disposition.take(),
                    last_external_http,
                ),
            );
        }
    }
    failure
}
