// @chip:circuit-pure
//! RouteCodex V4 upstream wire transport domain.
//!
//! Owns `ProviderAttempt` transitions, static credential resolution, and
//! buffered HTTP/SSE upstream attempts consuming linear `DispatchAuth` tokens.

pub mod credentials;
pub mod http_client;
pub mod sse_fold;
pub mod sse_fold_events;
pub mod stream_client;
pub mod stream_observe;
pub mod stream_usage;

pub use credentials::{resolve_static_credential, resolve_static_credential_for_provider};
pub use http_client::{
    execute_attempt, filter_custom_headers, ProviderAttemptOutcome, ProviderWireRequest,
    StreamSettlement, StreamUsageSummary, UpstreamAuthScheme,
};
pub use sse_fold::fold_sse_to_completion_json;
pub use stream_client::{
    execute_streaming_attempt, execute_streaming_attempt_with_options,
    execute_streaming_attempt_with_translator, SseLineTranslator,
};
pub use stream_observe::{
    extract_terminal_sse_error, extract_usage_from_value, is_deliverable_responses_added_item,
    is_deliverable_responses_item,
};
pub use v4_ontology::sealed::DispatchAuth;
pub use v4_ontology::states::{
    ProviderAttemptAction, ProviderAttemptEvent, ProviderAttemptState,
    PROVIDER_ATTEMPT_TRANSITIONS,
};

#[cfg(test)]
mod stream_client_tests;
#[cfg(test)]
mod transport_tests;
