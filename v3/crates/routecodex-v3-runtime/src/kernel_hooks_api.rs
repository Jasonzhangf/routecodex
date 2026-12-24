//! Facade for kernel-owned typed hook catalog and direct source-error helper.

pub(crate) use crate::kernel::direct_request_key_hooks::{
    apply_v3_direct_request_key_hook, default_v3_direct_request_key_hook_catalog,
    V3DirectRequestKeyHookCatalog, V3DirectRequestProtocol,
};
pub(crate) use crate::kernel::V3DirectSseTypedHookCatalog;

use routecodex_v3_error::{V3ErrorSourceKind, V3InternalErrorCode};

pub(crate) fn direct_internal_source_error(
    stage: &'static str,
    code: &'static str,
    error: impl Into<String>,
    internal_code: V3InternalErrorCode,
) -> crate::shared_parts::V3DirectSourceError {
    crate::provider_failure_runtime_policy::raise_v3_source_via_err01(
        V3ErrorSourceKind::RuntimeFailure,
        stage,
        code,
        error.into(),
        crate::operation_runner::V3Err01SourceInput::Internal(internal_code),
    )
    .map(|(_, source)| source)
}
