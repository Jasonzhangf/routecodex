//! Provider error projection shared by Relay, Direct and probe consumers.

use crate::provider_failure_mapping::{
    run_provider_failure_mapping, ProviderFailurePlannedAttachment,
};
pub(crate) use crate::provider_failure_mapping::{
    source_code_for_external_provider_error, upstream_request_id_from_headers,
};
use routecodex_v3_provider_responses::V3ProviderError;

pub(crate) fn build_v3_provider_error_source(
    stage: &'static str,
    error: V3ProviderError,
) -> crate::shared_parts::V3DirectSourceError {
    let plan = run_provider_failure_mapping(stage, &error);
    match plan.attachment {
        ProviderFailurePlannedAttachment::Plain => crate::shared_parts::direct_plain_error(
            plan.source_kind,
            plan.effective_stage,
            plan.direct_code,
            plan.display_message,
        ),
        ProviderFailurePlannedAttachment::Internal(code) => {
            crate::shared_parts::direct_internal_error(
                plan.source_kind,
                plan.effective_stage,
                plan.direct_code,
                plan.display_message,
                code,
            )
        }
        ProviderFailurePlannedAttachment::External(ext) => {
            crate::shared_parts::direct_external_error(
                plan.source_kind,
                plan.effective_stage,
                plan.direct_code,
                plan.display_message,
                ext,
            )
        }
    }
}
