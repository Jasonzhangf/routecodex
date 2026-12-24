mod error;
pub mod global_cooldown;
mod health;
pub mod in_flight_tracker;
pub mod key_health;
mod opencode_zen_headers;
pub mod probe;
mod provider_auth;
mod provider_cooldown_probe;
mod provider_identity;
pub use provider_cooldown_probe::V3ProviderCooldownProbeKey;
pub mod raw_response;
mod shared;
pub mod transport;
pub mod transport_handoff;
pub mod wire;

pub use error::{
    V3ProviderBodyReadFailure, V3ProviderBodyReadFailureOrigin, V3ProviderError,
    V3ProviderHttpFailure, V3ProviderInternalTransportLane,
};
pub use global_cooldown::{
    V3ProviderCooldownCoordinator, V3ProviderCooldownFailureClass, V3ProviderCooldownKey,
    V3ProviderCorrelationKey, V3ProviderCorrelationState,
};
pub use health::{
    apply_cooldown_transition, decide_provider_correlation_action, derive_probe_cooldown_state,
    enabled_cooldown_operations, evaluate_cooldown_transition, provider_correlation_signature,
    v3_health_record_and_schedule_probe_chain_descriptor,
    v3_health_record_and_schedule_probe_circuit, V3CooldownEnabledOp, V3CooldownEntryKind,
    V3CooldownLifecycleState, V3CooldownOp, V3CooldownOpContext, V3CooldownTransitionPlan,
    V3EpisodePlan, V3HealthColdTable, V3HealthFoldedPort, V3HealthHotEvent, V3HealthRecordHotInput,
    V3HealthRuleResolvedPort, V3HealthScheduleDecision, V3HealthStreakKind, V3MatchedPolicyHot,
    V3ProviderAllAvailable, V3ProviderAvailabilityProjection, V3ProviderAvailabilityReader,
    V3ProviderAvailabilityRegistry, V3ProviderCorrelationAction, V3ProviderFailureCooldownScope,
    V3ProviderFailurePolicy, V3ProviderFailureRecord, V3ProviderHealthError,
    V3ProviderHealthListenerScope, V3ProviderHealthStore, V3ProviderMatchedPolicyRule,
    V3ProviderSessionAvailabilityReader, V3_COOLDOWN_MANUAL_MAX_MS,
};
pub use key_health::{
    V3ProviderBusinessRecoveryAcquisition, V3ProviderHealthProbePermit,
    V3ProviderKeyHealthProjection, V3ProviderKeyHealthStore, V3ProviderProbePurpose,
    V3ProviderSchedulingProjection, V3ProviderSchedulingReader,
};
pub use opencode_zen_headers::stamp_opencode_zen_dynamic_request_headers;
pub use probe::{build_v3_provider_global_probe_request, build_v3_provider_global_request};
pub use provider_auth::{V3DiscoveredModel, V3DiscoveredModelSource, V3ResolvedProviderAuth};
pub use provider_identity::{V3ProviderIdentityRef, V3ProviderKeyRef};
pub use raw_response::{
    V3ProviderResp14Raw, V3ProviderResponseBody, V3ProviderResponseBodyKind,
    V3ProviderResponseHeader, V3ProviderSseStream,
};
pub use routecodex_v3_error::{
    V3ProviderErrorFingerprint, V3ProviderFailureAction, V3ProviderHealthScope,
    V3ProviderRecoveryKind,
};
pub use transport::{
    build_openai_images_endpoint_url, build_v3_anthropic_provider_request_header,
    build_v3_transport_13_responses_http_request_from_parts,
    build_v3_transport_13_responses_http_request_from_parts_with_timeout,
    build_v3_transport_13_responses_http_request_from_parts_with_timeout_and_concurrency,
    build_v3_transport_13_responses_http_request_from_v3_provider_12,
    build_v3_transport_13_responses_http_request_with_provider_headers_from_parts,
    build_v3_transport_13_responses_request_from_v3_provider_12,
    build_v3_transport_13_responses_request_from_wire_parts, discover_v3_provider_model_entries,
    discover_v3_provider_models, is_v3_anthropic_provider_request_header_name,
    ProviderResponsesTransport, ReqwestResponsesTransport, ResponsesTransport,
    V3ProviderCancellation, V3ProviderRawHttpBody, V3ProviderRequestHeader,
    V3Transport13ResponsesHttpRequest, V3Transport13ResponsesRequest,
    V3_RESPONSES_CLIENT_IDENTITY_HEADER_NAMES,
};
pub use transport_handoff::{
    V3ProviderTransportAttemptBroker, V3ProviderTransportAttemptControl,
    V3ProviderTransportAttemptKey, V3ProviderTransportAttemptState, V3ProviderTransportCheckpoint,
    V3ProviderTransportHandoffScope, V3ProviderTransportKind, V3ProviderTransportSendFact,
    V3ProviderTransportSendGuard, V3ProviderTransportSendGuardError,
    V3ProviderTransportSendGuardStage, V3ProviderTransportSendPhase,
};
pub use wire::{
    apply_v3_chat_reasoning_cipher_policy, apply_v3_response_cipher_policy,
    build_v3_provider_12_responses_wire_payload, v3_provider_auth_handle_from_manifest_entry,
    v3_provider_auth_secret_handle_from_declaration_fields, V3Provider12ResponsesWirePayload,
    V3ProviderAuthHandle, V3ProviderAuthSecretHandle, V3ResponsesProviderTarget,
    V3ResponsesRequestEndpoint, V3ResponsesStreamIntent,
};
