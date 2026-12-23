use crate::direct_response_hooks::V3DirectResponseCompatBlock;
use crate::execution_control::V3SharedProviderAttemptSseStream as V3ProviderAttemptSseStream;
use crate::hooks::{build_v3_provider_error_source, V3HookRegistry};
use crate::hub_v1::{
    record_v3_provider_sse_json_frame_for_protocol, V3HubProviderWireProtocol,
    V3RuntimeObservability, V3RuntimeProviderFailureEventSink, V3RuntimeProviderFailureObservation,
    V3RuntimeRouteSelectionEventSink, V3RuntimeStreamObservation,
};
use crate::nodes::*;
use crate::provider_failure_runtime_policy::V3ProviderFailureRuntimeHealth;
use crate::runtime_timing::{V3RuntimeObservabilityAccumulator, V3RuntimeTimingState};
use crate::shared_parts::V3ProviderAttemptBody;
use async_trait::async_trait;
use futures_util::{stream, StreamExt};
use routecodex_v3_config::V3Config05ManifestPublished;
use routecodex_v3_debug::{V3DebugError, V3DebugRuntime, V3DryRunFixture};
#[cfg(test)]
use routecodex_v3_error::V3Error05ExecutionAction;
#[cfg(test)]
use routecodex_v3_error::V3_ERROR_CHAIN_NODE_IDS;
use routecodex_v3_error::{
    build_v3_error_01_source_raised, build_v3_error_01_source_raised_external,
    V3Error01SourceRaised, V3Error05ExecutionDecision, V3Error06ClientProjected,
    V3ErrorActionScope, V3ErrorHandlingCenter, V3ErrorSourceKind, V3ExternalErrorKind,
    V3ExternalErrorLink, V3ExternalHttpWitness, V3ProviderFailureSessionScope,
    V3ProviderTerminalDisposition, V3_TRANSIENT_TRANSPORT_HANG_CODE,
};
use routecodex_v3_provider_responses::{
    ReqwestResponsesTransport, ResponsesTransport, V3ProviderAvailabilityReader, V3ProviderError,
    V3ProviderFailureRecord, V3ProviderResp14Raw, V3ProviderResponseHeader,
    V3Transport13ResponsesHttpRequest,
};
use routecodex_v3_sse::{
    build_v3_sse_transport_in_01_raw_chunk,
    build_v3_sse_transport_out_04_from_v3_sse_transport_in_03, SseField, SseIncrementalDecoder,
    SseTransportIn03ValidatedFrameStream, SseTransportLimits,
};
use routecodex_v3_target::{V3ActiveKeyEpisode, V3TargetCandidate};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, OnceLock};

pub mod direct_request_key_hooks;
#[path = "kernel/direct_runtime_helpers_stream.rs"]
pub(crate) mod direct_runtime_helpers_stream;
#[cfg(test)]
pub(crate) use crate::runtime_timing::V3RuntimeTimingSummary;
#[cfg(test)]
use direct_runtime_helpers::record_v3_direct_provider_failure_record;
#[cfg(test)]
pub(crate) use direct_runtime_helpers::run_v3_direct_provider_failure_policy;
#[cfg(feature = "test-hooks")]
#[doc(hidden)]
pub use direct_runtime_helpers_stream::v3_test_set_direct_sse_frame_fault;
pub(crate) use direct_runtime_helpers_stream::wrap_direct_sse_provider_event_json_observation_stream_with_compat as wrap_direct_sse_provider_event_json_observation_stream_with_compat_hook;
#[cfg(test)]
pub(crate) use direct_runtime_helpers_stream::{candidate_key, error_output};
#[cfg(test)]
pub(crate) use direct_runtime_helpers_stream::{
    collect_direct_sse_attempt_after_terminal, direct_attempt_store_error_source,
    sdk_fault_leaf_source, source_failure_output_with_observability_and_snapshots,
    target_exhausted_output_with_observability, test_direct_sse_attempt_stream,
    wrap_direct_sse_provider_event_json_observation_stream,
};
pub(crate) use direct_runtime_helpers_stream::{
    require_static_hooks, runtime_source, validate_initial_direct_plan,
};
#[cfg(test)]
pub(crate) use direct_state::V3DirectDebugNodePublication;
#[path = "kernel/direct_response_thinking_compat.rs"]
mod direct_response_thinking_compat;
pub(crate) use direct_response_thinking_compat::{
    rewrite_v3_direct_thinking_attempt, wrap_v3_direct_responses_thinking_tag_consumer_stream,
};
#[path = "kernel/direct_protocol_plan.rs"]
mod direct_protocol_plan;
#[cfg(test)]
pub(crate) use direct_protocol_plan::execute_v3_responses_direct_runtime_kernel_with_transport_debug_core;
pub(crate) use direct_protocol_plan::protocol_candidate_keys_for_decision_mode;
pub use direct_protocol_plan::{
    execute_v3_responses_direct_dry_run_runtime,
    execute_v3_responses_direct_dry_run_runtime_with_client_identity,
    execute_v3_responses_direct_dry_run_runtime_with_initial_target,
    plan_v3_responses_protocol_execution_with_provider_health,
    plan_v3_responses_protocol_execution_with_recovery,
};
pub(crate) use direct_state::protocol_plan_operator_fault;
mod direct_client_sse_collapse;
mod direct_execution_control;
mod direct_runtime_timing;
mod direct_sse_consumers;
use direct_execution_control::resolve_v3_direct_request_execution_control;
use direct_runtime_timing::finish_v3_direct_runtime_timing;
pub(crate) use direct_sse_consumers::V3DirectSseTypedHookCatalog;
mod v3_direct_gemini_codec;
mod v3_direct_images_codec;
pub(crate) mod v3_direct_protocol_codec;
pub use crate::operation_runner::provider_request::{
    V3DirectProviderRequest, V3DirectProviderRequestError,
};
pub use v3_direct_gemini_codec::V3GeminiDirectCodec;
pub use v3_direct_images_codec::{
    extract_multipart_boundary, extract_multipart_text_field, V3ImagesDirect11Policy,
    V3ImagesDirectCodec, V3Req04StandardizedImages,
};
pub use v3_direct_protocol_codec::{
    V3ChatDirectCodec, V3DirectProtocolCodec, V3DirectResponseProjectionFuture,
    V3ResponsesDirectCodec, V3ResponsesDirectControl,
};
mod v3_direct_anthropic_codec;
pub use v3_direct_anthropic_codec::{
    V3AnthropicDirect11Policy, V3AnthropicDirectCodec, V3Req04StandardizedAnthropic,
};
#[path = "kernel/default_transport.rs"]
mod default_transport;
pub use default_transport::{
    default_provider_transport_handoff_checkpoints, default_responses_transport,
    restore_default_provider_transport_handoff_checkpoints,
};
mod direct_kernel_entrypoints;
mod direct_state;
pub use direct_kernel_entrypoints::{
    execute_v3_responses_direct_runtime_kernel,
    execute_v3_responses_direct_runtime_kernel_with_shared_state_and_default_transport_debug,
    execute_v3_responses_direct_runtime_kernel_with_shared_state_default_transport_debug_and_initial_target,
};
use direct_state::V3ResponsesDirectRuntimeCoreState;
pub(crate) use direct_state::V3ResponsesRefillPrefix;
pub use direct_state::{
    project_v3_protocol_execution_plan_failure, V3ResponsesDirectRuntimeOutput,
    V3ResponsesDirectRuntimeSharedState, V3ResponsesProtocolExecutionPlan,
    V3ResponsesProtocolExecutionPlanFailure, V3ResponsesProtocolRelayHandoff,
};

pub(crate) fn finalize_direct_runtime_output(
    driver: &mut crate::operation_runner::V3RequestExecutionDriver,
    output: V3ResponsesDirectRuntimeOutput,
) -> V3ResponsesDirectRuntimeOutput {
    if driver.finalize_receipt().is_some() {
        return output;
    }
    let is_business_commit = output.error_chain.is_none()
        && output.protocol_relay_handoff.is_none()
        && output.terminal_disposition.is_none();
    let reason = crate::operation_runner::derive_request_finalize_reason(
        is_business_commit,
        output.protocol_relay_handoff.is_some(),
        output.terminal_disposition.as_ref(),
        output.diagnostic_source.as_ref(),
    );
    match driver.finalize(reason) {
        Ok(_) => output,
        Err(error) => direct_execution_fault("RuntimeRequestFinalizer", error, output),
    }
}

fn direct_execution_fault(
    stage: &'static str,
    error: crate::operation_runner::OperationRunnerError,
    output: V3ResponsesDirectRuntimeOutput,
) -> V3ResponsesDirectRuntimeOutput {
    let mut fault = direct_runtime_helpers_stream::build_direct_fault_output(
        direct_runtime_helpers_stream::sdk_fault_leaf_source(stage, error),
        output.diagnostic_source,
        crate::provider_failure_runtime_policy::sdk_fault_terminal_evidence(
            output.terminal_disposition,
            None,
        ),
        output.node_trace,
        output.observability,
        output.provider_request_snapshot,
        output.provider_response_snapshot,
    );
    fault.request_execution_control = output.request_execution_control;
    fault.stream_observation = output.stream_observation;
    fault
}

fn direct_start_fault(
    error: crate::operation_runner::OperationRunnerError,
) -> V3ResponsesDirectRuntimeOutput {
    direct_runtime_helpers_stream::build_direct_fault_output(
        direct_runtime_helpers_stream::sdk_fault_leaf_source("V3Server03HttpRequestRaw", error),
        None,
        V3ProviderTerminalDisposition::NoResponse,
        vec![],
        None,
        None,
        None,
    )
}

async fn execute_v3_responses_direct_runtime_kernel_core<T: ResponsesTransport + ?Sized>(
    state: V3ResponsesDirectRuntimeCoreState,
    manifest: &V3Config05ManifestPublished,
    raw: V3Server03HttpRequestRaw,
    hook_registry: V3HookRegistry,
    transport: &T,
) -> V3ResponsesDirectRuntimeOutput {
    let mut fsm_driver = match crate::operation_runner::V3RequestExecutionDriver::start(
        raw.request_id.clone(),
        format!("responses-direct-{}", raw.request_id),
        state.request_origin_kind,
    ) {
        Ok(driver) => driver,
        Err(error) => return direct_start_fault(error),
    };
    let output = Box::pin(execute_v3_responses_direct_runtime_kernel_core_resident(
        state,
        manifest,
        raw,
        hook_registry,
        transport,
        Some(&mut fsm_driver),
    ))
    .await;
    finalize_direct_runtime_output(&mut fsm_driver, output)
}

async fn execute_v3_responses_direct_runtime_kernel_core_resident<
    T: ResponsesTransport + ?Sized,
>(
    state: V3ResponsesDirectRuntimeCoreState,
    manifest: &V3Config05ManifestPublished,
    raw: V3Server03HttpRequestRaw,
    hook_registry: V3HookRegistry,
    transport: &T,
    fsm_driver: Option<&mut crate::operation_runner::V3RequestExecutionDriver>,
) -> V3ResponsesDirectRuntimeOutput {
    require_static_hooks(&hook_registry);
    let V3ResponsesDirectRuntimeCoreState {
        client_identity_headers,
        now_epoch_ms,
        provider_health,
        active_keys,
        initial_selected_target,
        initial_expanded,
        initial_request_local_busy_candidates: _,
        initial_route_policy_scope,
        initial_route_policy_pending,
        initial_protocol_decision,
        initial_standardized_request,
        request_origin_kind,
        initial_plan_trace,
        provider_health_neutral,
        allow_exhaustion_rescue_probe,
        provider_failure_event_sink,
        route_selection_event_sink,
        observability_accumulator,
        request_execution_control,
    } = state;
    let provider_health =
        provider_health.unwrap_or_else(|| V3ProviderFailureRuntimeHealth::from_manifest(manifest));
    let request_key_catalog =
        crate::kernel::direct_request_key_hooks::default_v3_direct_request_key_hook_catalog();
    v3_direct_core::execute_v3_direct_runtime_kernel_core_resident::<V3ResponsesDirectCodec, T>(
        V3ResponsesDirectControl { hook_registry },
        manifest,
        raw,
        transport,
        provider_health,
        now_epoch_ms,
        allow_exhaustion_rescue_probe,
        provider_failure_event_sink.as_ref(),
        route_selection_event_sink.as_ref(),
        &request_key_catalog,
        active_keys,
        v3_direct_core::V3DirectExecutionOptions {
            client_identity_headers,
            provider_health_neutral,
            initial_selected_target,
            initial_protocol_decision,
            initial_standardized_request,
            request_origin_kind,
            initial_expanded,
            initial_route_policy_scope,
            initial_route_policy_pending,
            observability_accumulator,
            request_execution_control,
            initial_plan_trace,
        },
        fsm_driver,
    )
    .await
}

mod direct_runtime_helpers;
mod v3_direct_core;
use direct_runtime_helpers::{
    build_v3_direct_source_raised_external, v3_direct_retired_continuation_error,
};
#[cfg(test)]
use direct_runtime_helpers::{
    v3_direct_selection_now_ms, V3DirectProviderFailurePolicyContext,
    V3DirectProviderFailurePolicyState,
};
#[cfg(test)]
pub(crate) use v3_direct_core::bind_direct_sse_stream_observation;
pub use v3_direct_core::{
    execute_v3_direct_runtime_kernel_core, execute_v3_direct_runtime_kernel_core_with_active_keys,
    execute_v3_direct_runtime_kernel_core_with_key_catalog,
};
#[cfg(test)]
mod tests;
