mod persistence;
mod projection;
mod terminal_cause;
mod types;

pub(crate) use persistence::V3WebuiObservability;
pub(crate) use projection::{
    build_v3_obs_request_key, record_v3_observability_event, record_v3_webui_error_projection,
    v3_obs_error_projection_for_direct_frame, v3_obs_lane_holds_typed_error06,
    V3_OBS_SOURCE_ERROR01_CLIENT_DISCONNECT,
};
pub(crate) use terminal_cause::{
    provider_terminal_cause, provider_terminal_source_is_observable, V3ProviderTerminalCause,
};
pub(crate) use types::{
    V3ObsErrorProjection, V3ObsErrorTruth, V3ObsEventType, V3ObsRequestMeta, V3ObsScope,
};
