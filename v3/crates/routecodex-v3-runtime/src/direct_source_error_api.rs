//! Compatibility facade for runtime error/response-id helpers owned by shared_parts.
//!
//! Top-level runtime modules import these helpers through this single facade so
//! hub_v1 and operation_runner do not take a direct module-dependency edge on
//! shared_parts. The implementation remains in shared_parts.

pub(crate) use crate::shared_parts::{
    direct_internal_error, direct_plain_error, direct_source_error,
    guard_v3_provider_sse_first_frame, raise_v3_runtime_failure_source,
    strip_v3_response_id_from_json_body, v3_route_plan_error_source,
    v3_strip_client_response_id_enabled_for_server, V3DirectSourceError, V3DirectSourceResult,
    V3SseFirstFrameGuardError,
};
