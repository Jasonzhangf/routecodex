use super::*;
use crate::provider_failure_runtime_policy::V3RelayErrorOperatorFault;
use routecodex_v3_error::V3Error01SourceRaised;
use routecodex_v3_provider_responses::V3ProviderBodyReadFailure;
use serde_json::Value;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use crate::nodes::{
    V3Execution11ProtocolDecision, V3Req04StandardizedResponses, V3RequestExecutionControl,
};

#[derive(Debug)]
pub struct V3ResponsesProtocolRelayHandoff {
    /// The captured refill when the current round differs from the client input.
    pub refill_request: Option<(
        serde_json::Value,
        crate::operation_runner::V3RequestOriginKind,
    )>,
    pub(crate) refill_prefix: V3ResponsesRefillPrefix,
    pub active_keys: Option<Arc<routecodex_v3_target::V3ActiveKeySelectionState>>,
    pub target: routecodex_v3_target::V3Target10ConcreteProviderSelected,
    pub expanded: routecodex_v3_target::V3Target09CandidateSetExpanded,
    pub request_local_busy_candidates: BTreeSet<String>,
    pub route_policy_pending: Option<crate::route_policy::V3RoutePolicyPendingGuard>,
    pub route_policy_scope: Option<crate::route_policy::V3RoutePolicyScope>,
    pub node_trace: Vec<&'static str>,
    pub provider_failure_events: Vec<V3RuntimeProviderFailureObservation>,
    pub observability_accumulator: V3RuntimeObservabilityAccumulator,
    pub request_execution_control: V3RequestExecutionControl,
}

impl V3ResponsesProtocolRelayHandoff {
    pub fn relay_runtime_seeds(&self) -> V3ResponsesRelayRuntimeSeeds {
        V3ResponsesRelayRuntimeSeeds {
            request_origin_kind: self.refill_request.as_ref().map(|(_, origin)| *origin),
            refill_prefix: self.refill_prefix.clone(),
            active_keys: self.active_keys.clone(),
            route_policy_pending: self.route_policy_pending.clone(),
            route_policy_scope: self.route_policy_scope.clone(),
            observability_accumulator: Some(self.observability_accumulator.clone()),
            request_execution_control: Some(self.request_execution_control.clone()),
            request_local_busy_candidates: self.request_local_busy_candidates.clone(),
            ..Default::default()
        }
    }
}

#[derive(Debug, Clone)]
pub struct V3ResponsesProtocolExecutionPlan {
    pub(crate) request_origin_kind: crate::operation_runner::V3RequestOriginKind,
    pub(crate) refill_prefix: V3ResponsesRefillPrefix,
    /// Native Normalize output from HTTP preplanning. Relay handoffs have no
    /// native output and leave this unset; Direct normalizes their raw input.
    pub(crate) native_ingress: Option<V3Req04StandardizedResponses>,
    pub decision: V3Execution11ProtocolDecision,
    pub node_trace: Vec<&'static str>,
    // Candidate set expanded at Target09 during planning; carried so the
    // kernel can reselect inside the Target on provider failure without
    // re-entering the Router (Router re-entry after Target10 is forbidden).
    pub expanded: routecodex_v3_target::V3Target09CandidateSetExpanded,
    // Candidate keys whose protocol decision matches the initial `decision.mode`;
    // initial Relay entry may use this as an admission set, but provider-failure
    // reselection must not treat it as a Direct/Relay protocol lock.
    pub protocol_candidate_keys: BTreeSet<String>,
    pub request_local_busy_candidates: BTreeSet<String>,
    pub _route_policy_pending: Option<crate::route_policy::V3RoutePolicyPendingGuard>,
    pub _route_policy_scope: Option<crate::route_policy::V3RoutePolicyScope>,
}

impl V3ResponsesProtocolExecutionPlan {
    pub fn relay_runtime_seeds(&self) -> V3ResponsesRelayRuntimeSeeds {
        V3ResponsesRelayRuntimeSeeds {
            route_policy_pending: self._route_policy_pending.clone(),
            route_policy_scope: self._route_policy_scope.clone(),
            request_local_busy_candidates: self.request_local_busy_candidates.clone(),
            ..Default::default()
        }
    }
}

pub type V3ResponsesRelayClientStream = crate::nodes::V3CommittedClientSseStream;

pub enum V3ResponsesRelayClientBody {
    Json(Value),
    Sse(V3ResponsesRelayClientStream),
}

impl From<String> for V3ResponsesRelayRuntimeError {
    fn from(value: String) -> Self {
        Self::Target(value)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct V3ResponsesRelayRuntimeInput {
    pub server_id: String,
    pub failure_session_scope: V3ProviderFailureSessionScope,
    pub request_id: String,
    pub payload: Value,
}

pub struct V3ResponsesRelayRuntimeOutput {
    pub status: u16,
    pub terminal_disposition: Option<routecodex_v3_error::V3ProviderTerminalDisposition>,
    pub client_body: V3ResponsesRelayClientBody,
    pub node_trace: Vec<&'static str>,
    pub error_chain: Option<Vec<&'static str>>,
    pub observability: Option<V3RuntimeObservability>,
    pub diagnostic_source: Option<V3Error01SourceRaised>,
    pub diagnostic_cause: Option<V3Error01SourceRaised>,
    pub stream_observation: Option<V3RuntimeStreamObservation>,
    pub finalized_response: Option<Value>,
    pub provider_snapshots: Option<V3ResponsesRelayProviderSnapshots>,
    pub protocol_direct_handoff: Option<V3ResponsesProtocolDirectHandoff>,
    /// Request-local execution custody retained for Server flight-record closeout.
    pub request_execution_control: Option<crate::nodes::V3RequestExecutionControl>,
}

#[derive(Debug)]
pub struct V3ResponsesProtocolDirectHandoff {
    pub request_payload: Value,
    pub plan: V3ResponsesProtocolExecutionPlan,
    pub route_policy_pending: Option<crate::route_policy::V3RoutePolicyPendingGuard>,
    pub route_policy_scope: Option<crate::route_policy::V3RoutePolicyScope>,
    pub node_trace: Vec<&'static str>,
    pub provider_failure_events: Vec<V3RuntimeProviderFailureObservation>,
    pub observability_accumulator: V3RuntimeObservabilityAccumulator,
    pub request_execution_control: crate::nodes::V3RequestExecutionControl,
}

/// Carry-over inputs that seed a Relay run from an upstream Direct/protocol plan
/// or Direct handoff. Grouped so the call sites stay compact.
#[derive(Clone, Default)]
pub struct V3ResponsesRelayRuntimeSeeds {
    pub request_origin_kind: Option<crate::operation_runner::V3RequestOriginKind>,
    pub(crate) refill_prefix: V3ResponsesRefillPrefix,
    pub request_purpose: Option<crate::nodes::V3RequestPurpose>,
    /// Actual client identity headers for this request. Provider-declared
    /// headers retain precedence when the transport request merges them.
    pub client_identity_headers: Vec<(String, String)>,
    pub route_policy_pending: Option<crate::route_policy::V3RoutePolicyPendingGuard>,
    pub route_policy_scope: Option<crate::route_policy::V3RoutePolicyScope>,
    pub observability_accumulator: Option<V3RuntimeObservabilityAccumulator>,
    pub request_execution_control: Option<crate::nodes::V3RequestExecutionControl>,
    pub image_history: Option<crate::V3ImageHistoryView>,
    pub request_local_busy_candidates: BTreeSet<String>,
    /// Listener-owned selection control. This is separate from Provider health
    /// and is never serialized with request or response payloads.
    pub active_keys: Option<Arc<routecodex_v3_target::V3ActiveKeySelectionState>>,
}

pub enum V3ResponsesRelayDryRunOutcome {
    Foundation(crate::V3FoundationRuntimeOutput),
    DirectHandoff(V3ResponsesProtocolDirectHandoff),
}

#[cfg(test)]
impl V3ResponsesRelayDryRunOutcome {
    pub(crate) fn into_foundation(self) -> crate::V3FoundationRuntimeOutput {
        match self {
            Self::Foundation(output) => output,
            Self::DirectHandoff(_) => project_v3_debug_failure(
                "V3Execution11ProtocolDecision",
                V3DebugError::MalformedFixture(
                    "Responses Relay provider-request dry run requires its Direct handoff owner"
                        .to_string(),
                ),
            ),
        }
    }
}

pub type V3RuntimeProviderFailureEventSink = Arc<
    dyn Fn(&V3RuntimeObservability, &V3RuntimeProviderFailureObservation) + Send + Sync + 'static,
>;

pub type V3RuntimeRouteSelectionEventSink =
    Arc<dyn Fn(&V3RuntimeObservability) + Send + Sync + 'static>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct V3ResponsesRelayProviderSnapshotCapture {
    pub provider_request: bool,
    pub provider_response: bool,
}

impl V3ResponsesRelayProviderSnapshotCapture {
    pub fn new(provider_request: bool, provider_response: bool) -> Self {
        Self {
            provider_request,
            provider_response,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct V3ResponsesRelayProviderSnapshots {
    pub provider_request: Option<Value>,
    pub provider_response: Option<Value>,
}

/// Provider-wire evidence carried beside relay output until the server snapshot
/// owner persists it. This is observability side-channel data; it must never be
/// projected into the client response.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct V3RelayProviderSnapshots {
    pub provider_request: Option<Value>,
    pub provider_response: Option<Value>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct V3ResponsesRelayRetryPolicy {
    pub same_candidate_retries: usize,
}

impl V3ResponsesRelayRetryPolicy {
    pub(crate) fn from_manifest(manifest: &V3Config05ManifestPublished) -> Self {
        // Every provider failure changes the candidate. RetrySame is retained
        // only as a config compatibility enum and never grants production
        // same-candidate retries.
        let _ = manifest;
        Self {
            same_candidate_retries: 0,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct V3RuntimeUsageSummary {
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub total_tokens: Option<u64>,
    pub cached_tokens: Option<u64>,
    /// Anthropic/MiniMax/glm-5.3 cache read (cached prompt hit). Distinct from
    /// `cached_tokens`, which is the OpenAI/Responses sub-count of input and
    /// historically collapsed Anthropic read+creation into one number.
    pub cache_read_input_tokens: Option<u64>,
    /// Anthropic cache write (creation). Tracked separately so admin/UI can
    /// show it without folding it into the hit denominator.
    pub cache_creation_input_tokens: Option<u64>,
}

/// Accepted prior rounds waiting for the final Responses projection.
#[derive(Debug, Clone, Default)]
pub(crate) struct V3ResponsesRefillPrefix {
    pub(crate) items: Vec<serde_json::Value>,
    pub(crate) usage: Option<V3RuntimeUsageSummary>,
}

pub use crate::provider_failure_observation::{
    V3RuntimeProviderFailedAttemptEvidence, V3RuntimeProviderFailureObservation,
};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct V3RuntimeObservability {
    pub entry_protocol: String,
    pub execution_mode: String,
    pub transport: String,
    pub routing_group_id: Option<String>,
    pub route_classification_reason: Option<String>,
    pub pool_id: Option<String>,
    pub provider_id: Option<String>,
    pub auth_alias: Option<String>,
    pub provider_key: Option<String>,
    pub provider_type: Option<String>,
    pub model_id: Option<String>,
    pub wire_model: Option<String>,
    pub provider_status: Option<u16>,
    pub response_status: Option<String>,
    pub finish_reason: Option<String>,
    pub attempts: Option<usize>,
    pub unavailable_candidates: Vec<String>,
    pub provider_failure_events: Vec<V3RuntimeProviderFailureObservation>,
    pub target_path: Vec<String>,
    pub usage: Option<V3RuntimeUsageSummary>,
    pub timing: Option<V3RuntimeTimingSummary>,
}

#[derive(Debug, Clone, Default)]
pub struct V3RuntimeStreamObservation {
    inner: Arc<Mutex<V3RuntimeStreamObservationSnapshot>>,
    direct_explicit_finish_reason: Arc<Mutex<Option<String>>>,
    control: Arc<Mutex<V3RuntimeStreamControlState>>,
    /// Typed attempt-local fact recorded while the complete native provider
    /// stream is processed. It is physically separate from the diagnostic
    /// snapshot (`provider_raw_sse`) so a 2 MiB diagnostic cap or a split UTF-8
    /// chunk can never hide a provider-explicit reasoning summary.
    source_summary_observed: Arc<AtomicBool>,
    projection_drop_context: crate::projection_drop_log::V3ProjectionDropContext,
}

impl routecodex_v3_protocols::SseObservationErrorSink for V3RuntimeStreamObservation {
    fn record_observation_error(&self, message: &str) -> Result<(), String> {
        V3RuntimeStreamObservation::record_observation_error(self, message)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3RuntimeSemanticTerminal {
    Success,
    Failure,
}

#[derive(Debug, Clone, Default)]
struct V3RuntimeStreamControlState {
    semantic_terminal: Option<V3RuntimeSemanticTerminal>,
    provider_business_content: bool,
    client_disconnect: bool,
    codec_failure: bool,
    /// Attempt-local typed Error handoff, physically separate from snapshots.
    response_governance_failure: Option<super::V3HubRelayResponseError>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct V3RuntimeStreamObservationSnapshot {
    pub response_status: Option<String>,
    pub finish_reason: Option<String>,
    pub usage: Option<V3RuntimeUsageSummary>,
    pub timing: Option<V3RuntimeTimingSummary>,
    pub typed_object_types: Vec<String>,
    pub provider_raw_sse: String,
    pub post_commit_error: Option<String>,
    /// Observation failures stay on the runtime side-channel.  They must not
    /// disappear silently and must never be mistaken for provider failure.
    pub observation_error: Option<String>,
}

#[derive(Clone)]
pub(crate) struct V3ResponsesRelayProviderFailure {
    pub(crate) status: u16,
    /// The upstream provider's real HTTP status; `None` when no HTTP response was
    /// received (network/transport failure or an internally synthesized failure).
    /// Never the client-facing projection status.
    pub(crate) provider_status: Option<u16>,
    /// A typed body-read failure for an HTTP response whose status and headers
    /// really arrived. `None` for a response-less transport failure and for a
    /// completely received upstream HTTP error. Its origin separates a real
    /// upstream read interruption from a local timer-driven wait.
    pub(crate) provider_body_read_failure: Option<V3ProviderBodyReadFailure>,
    pub(crate) policy_error_type: String,
    pub(crate) policy_error_message: String,
    pub(crate) provider_id: String,
    pub(crate) source_stage: &'static str,
    pub(crate) observability: Option<V3RuntimeObservability>,
    pub(crate) terminal_projection: Option<routecodex_v3_error::V3Error06ClientProjected>,
    pub(crate) terminal_disposition: Option<routecodex_v3_error::V3ProviderTerminalDisposition>,
    pub(crate) error_operator_fault: Option<V3RelayErrorOperatorFault>,
    pub(crate) failed_attempt_evidence: Option<Arc<V3RuntimeProviderFailedAttemptEvidence>>,
    pub(crate) response_processing_code: Option<routecodex_v3_error::V3InternalErrorCode>,
    pub(crate) attempt_source: Option<routecodex_v3_error::V3Error01SourceRaised>,
}

impl From<V3RelayErrorOperatorFault> for V3ResponsesRelayProviderFailure {
    fn from(fault: V3RelayErrorOperatorFault) -> Self {
        Self {
            attempt_source: None,
            status: 599,
            provider_status: None,
            provider_body_read_failure: None,
            policy_error_type: fault.policy_failure.code.clone(),
            policy_error_message: fault.policy_failure.message.clone(),
            provider_id: "none".to_string(),
            source_stage: fault.policy_failure.source_stage,
            observability: None,
            terminal_projection: None,
            terminal_disposition: None,
            error_operator_fault: Some(fault),
            failed_attempt_evidence: None,
            response_processing_code: None,
        }
    }
}

impl V3RuntimeStreamObservation {
    pub(super) fn projection_drop_context(
        &self,
    ) -> &crate::projection_drop_log::V3ProjectionDropContext {
        &self.projection_drop_context
    }

    pub(crate) fn with_projection_drop_context(
        mut self,
        context: crate::projection_drop_log::V3ProjectionDropContext,
    ) -> Self {
        self.projection_drop_context = context;
        self
    }

    pub(crate) fn record_response_drops(
        &self,
        records: &mut [crate::projection_drop_log::V3ProjectionDropRecord],
    ) {
        self.projection_drop_context
            .restamp_response_and_emit(records);
    }

    #[cfg(test)]
    pub(crate) fn poison_diagnostics_for_test(&self) {
        let inner = self.inner.clone();
        let _ = std::thread::spawn(move || {
            let _guard = inner.lock().expect("diagnostics lock");
            panic!("poison diagnostics for terminal-control isolation test");
        })
        .join();
    }

    pub fn snapshot(&self) -> Result<V3RuntimeStreamObservationSnapshot, String> {
        self.inner
            .lock()
            .map(|snapshot| snapshot.clone())
            .map_err(|_| "V3 runtime stream observation state lock is poisoned".to_string())
    }

    pub(crate) fn record_source_summary_observed(&self) {
        self.source_summary_observed.store(true, Ordering::Release);
    }

    pub(crate) fn has_source_summary_observed(&self) -> bool {
        self.source_summary_observed.load(Ordering::Acquire)
    }

    pub(crate) fn record_observation_error(&self, error: &str) -> Result<(), String> {
        let mut snapshot = self
            .inner
            .lock()
            .map_err(|_| "V3 runtime stream observation state lock is poisoned".to_string())?;
        snapshot.observation_error = Some(error.to_string());
        Ok(())
    }

    pub(crate) fn has_semantic_terminal(&self) -> Result<bool, String> {
        Ok(self.semantic_terminal()?.is_some())
    }

    pub(crate) fn record_semantic_terminal(
        &self,
        terminal: V3RuntimeSemanticTerminal,
    ) -> Result<(), String> {
        self.control
            .lock()
            .map(|mut control| control.semantic_terminal = Some(terminal))
            .map_err(|_| "V3 runtime stream control state lock is poisoned".to_string())
    }

    pub(crate) fn record_provider_business_content(&self, has_content: bool) -> Result<(), String> {
        self.control
            .lock()
            .map(|mut control| control.provider_business_content |= has_content)
            .map_err(|_| "V3 runtime stream control state lock is poisoned".to_string())
    }

    pub(crate) fn has_provider_business_content(&self) -> Result<bool, String> {
        self.control
            .lock()
            .map(|control| control.provider_business_content)
            .map_err(|_| "V3 runtime stream control state lock is poisoned".to_string())
    }

    pub(crate) fn record_client_disconnect(&self) -> Result<(), String> {
        self.control
            .lock()
            .map(|mut control| control.client_disconnect = true)
            .map_err(|_| "V3 runtime stream control state lock is poisoned".to_string())
    }

    pub(crate) fn take_client_disconnect(&self) -> Result<bool, String> {
        self.control
            .lock()
            .map(|mut control| std::mem::take(&mut control.client_disconnect))
            .map_err(|_| "V3 runtime stream control state lock is poisoned".to_string())
    }

    pub(crate) fn record_codec_failure(&self) -> Result<(), String> {
        self.control
            .lock()
            .map(|mut control| control.codec_failure = true)
            .map_err(|_| "V3 runtime stream control state lock is poisoned".to_string())
    }

    pub(crate) fn take_codec_failure(&self) -> Result<bool, String> {
        self.control
            .lock()
            .map(|mut control| std::mem::take(&mut control.codec_failure))
            .map_err(|_| "V3 runtime stream control state lock is poisoned".to_string())
    }

    pub(crate) fn record_response_governance_failure(
        &self,
        error: super::V3HubRelayResponseError,
    ) -> Result<(), String> {
        let mut control = self
            .control
            .lock()
            .map_err(|_| "V3 stream Error handoff lock is poisoned".to_string())?;
        if control.response_governance_failure.is_none() {
            control.response_governance_failure = Some(error);
        }
        Ok(())
    }

    pub(crate) fn take_response_governance_failure(
        &self,
    ) -> Result<Option<super::V3HubRelayResponseError>, String> {
        self.control
            .lock()
            .map(|mut control| control.response_governance_failure.take())
            .map_err(|_| "V3 stream Error handoff lock is poisoned".to_string())
    }

    pub(crate) fn has_response_governance_failure(&self) -> Result<bool, String> {
        self.control
            .lock()
            .map(|control| control.response_governance_failure.is_some())
            .map_err(|_| "V3 stream Error handoff lock is poisoned".to_string())
    }

    pub fn semantic_terminal(&self) -> Result<Option<V3RuntimeSemanticTerminal>, String> {
        self.control
            .lock()
            .map(|control| control.semantic_terminal)
            .map_err(|_| "V3 runtime stream control state lock is poisoned".to_string())
    }

    pub fn merge_snapshot(
        &self,
        incoming: &V3RuntimeStreamObservationSnapshot,
    ) -> Result<(), String> {
        if let Some(terminal) =
            semantic_terminal_from_response_status(incoming.response_status.as_deref())
        {
            self.control
                .lock()
                .map_err(|_| "V3 runtime stream control state lock is poisoned".to_string())?
                .semantic_terminal = Some(terminal);
        }
        let mut snapshot = self
            .inner
            .lock()
            .map_err(|_| "V3 runtime stream observation state lock is poisoned".to_string())?;
        if incoming.response_status.is_some() {
            snapshot.response_status = incoming.response_status.clone();
        }
        if incoming.finish_reason.is_some() {
            snapshot.finish_reason = incoming.finish_reason.clone();
        }
        if incoming.usage.is_some() {
            snapshot.usage = incoming.usage.clone();
        }
        if incoming.timing.is_some() {
            snapshot.timing = incoming.timing;
        }
        if !incoming.typed_object_types.is_empty() {
            snapshot.typed_object_types = incoming.typed_object_types.clone();
        }
        if !incoming.provider_raw_sse.is_empty() {
            snapshot.provider_raw_sse = incoming.provider_raw_sse.clone();
        }
        if incoming.post_commit_error.is_some() {
            snapshot.post_commit_error = incoming.post_commit_error.clone();
        }
        if incoming.observation_error.is_some() {
            snapshot.observation_error = incoming.observation_error.clone();
        }
        Ok(())
    }

    pub fn record_provider_event_json(&self, event: &Value) -> Result<(), String> {
        self.record_provider_event_json_with_options(event, false)
    }

    /// Direct Responses SSE pre-hook variant. It records the same typed facts
    /// (usage, explicit provider reasons, response status, incomplete details,
    /// semantic terminal) but keeps the generic `requires_action` ->
    /// `finish_reason` inference off: only the governed sealed Direct result
    /// may infer a missing Direct reason.
    pub(crate) fn record_provider_event_json_without_generic_requires_action(
        &self,
        event: &Value,
    ) -> Result<(), String> {
        self.record_provider_event_json_with_options(event, true)
    }

    fn record_provider_event_json_with_options(
        &self,
        event: &Value,
        suppress_generic_requires_action: bool,
    ) -> Result<(), String> {
        let event_type = event.get("type").and_then(Value::as_str).map(str::trim);
        let semantic = event.get("response").unwrap_or(event);
        let response_status = semantic
            .get("status")
            .and_then(Value::as_str)
            .filter(|status| !status.trim().is_empty())
            .map(str::to_string)
            .or_else(|| {
                event
                    .get("status")
                    .and_then(Value::as_str)
                    .filter(|status| !status.trim().is_empty())
                    .map(str::to_string)
            })
            .or_else(|| infer_v3_runtime_response_status_from_provider_event_type(event_type));
        let usage = extract_v3_runtime_usage_summary(semantic)
            .or_else(|| extract_v3_runtime_usage_summary(event));
        let finish_reason = read_v3_runtime_finish_reason(semantic)
            .or_else(|| read_v3_runtime_finish_reason(event))
            .or_else(|| {
                if suppress_generic_requires_action {
                    None
                } else {
                    infer_v3_runtime_finish_reason_from_provider_event_json(
                        event_type,
                        response_status.as_deref(),
                    )
                }
            })
            .or_else(|| infer_v3_runtime_incomplete_finish_reason(event, event_type));
        // chat/gemini 等非 Responses 客户端 wire 没有 `status` 字段：语义
        // finish_reason 出现即代表该帧已到终态，推导 `completed` 供 console
        // 收口打印 usage（只写 observation 侧信道，绝不进入业务 payload）。
        let response_status = response_status.or_else(|| {
            finish_reason
                .as_deref()
                .filter(|_| event_type.is_none())
                .map(|_| "completed".to_string())
        });
        if response_status.is_none() && finish_reason.is_none() && usage.is_none() {
            return Ok(());
        }
        if let Some(terminal) = semantic_terminal_from_response_status(response_status.as_deref()) {
            self.control
                .lock()
                .map_err(|_| "V3 runtime stream control state lock is poisoned".to_string())?
                .semantic_terminal = Some(terminal);
        }
        let mut snapshot = self
            .inner
            .lock()
            .map_err(|_| "V3 runtime stream observation state lock is poisoned".to_string())?;
        if response_status.is_some() {
            snapshot.response_status = response_status;
        }
        if let Some(finish_reason) = finish_reason {
            if finish_reason == "tool_calls"
                || snapshot.finish_reason.as_deref() != Some("tool_calls")
            {
                snapshot.finish_reason = Some(finish_reason);
            }
        }
        if usage.is_some() {
            snapshot.usage = usage;
        }
        Ok(())
    }

    pub(crate) fn record_provider_raw_sse_chunk(&self, chunk: &[u8]) -> Result<(), String> {
        const MAX_PROVIDER_RAW_SSE_BYTES: usize = 2 * 1024 * 1024;
        let mut snapshot = self
            .inner
            .lock()
            .map_err(|_| "V3 runtime stream observation state lock is poisoned".to_string())?;
        if snapshot.provider_raw_sse.len() < MAX_PROVIDER_RAW_SSE_BYTES {
            let remaining = MAX_PROVIDER_RAW_SSE_BYTES - snapshot.provider_raw_sse.len();
            snapshot.provider_raw_sse.push_str(&String::from_utf8_lossy(
                &chunk[..chunk.len().min(remaining)],
            ));
        }
        Ok(())
    }

    pub(crate) fn record_typed_object_type(
        &self,
        protocol: &str,
        object_type: &str,
    ) -> Result<(), String> {
        let protocol = protocol.trim();
        let object_type = object_type.trim();
        if protocol.is_empty() || object_type.is_empty() {
            return Ok(());
        }
        let mut snapshot = self
            .inner
            .lock()
            .map_err(|_| "V3 runtime stream observation state lock is poisoned".to_string())?;
        let value = format!("{protocol}:{object_type}");
        if !snapshot.typed_object_types.contains(&value) {
            snapshot.typed_object_types.push(value);
        }
        Ok(())
    }

    pub(crate) fn record_finish_reason(&self, finish_reason: &str) -> Result<(), String> {
        let finish_reason = finish_reason.trim();
        if finish_reason.is_empty() {
            return Ok(());
        }
        let mut snapshot = self
            .inner
            .lock()
            .map_err(|_| "V3 runtime stream observation state lock is poisoned".to_string())?;
        snapshot.finish_reason = Some(finish_reason.to_string());
        Ok(())
    }

    /// Direct diagnostic write only. Preserve provider spelling and priority;
    /// do not mutate semantic-terminal control or generic observer behavior.
    pub(crate) fn record_direct_responses_finish_reason(
        &self,
        explicit: Option<String>,
        inferred: Option<String>,
        completion_terminal: bool,
    ) -> Result<(), String> {
        let mut prior_explicit = self
            .direct_explicit_finish_reason
            .lock()
            .map_err(|_| "V3 runtime Direct observation state lock is poisoned".to_string())?;
        if explicit.is_some() {
            *prior_explicit = explicit;
        }
        let reason = prior_explicit.clone().or(inferred);
        let mut snapshot = self
            .inner
            .lock()
            .map_err(|_| "V3 runtime stream observation state lock is poisoned".to_string())?;
        if reason.is_some() {
            snapshot.finish_reason = reason;
        } else if completion_terminal {
            // A generic nonterminal `requires_action` reason must not leak into
            // a later completed Direct payload that has no Direct result reason.
            snapshot.finish_reason = None;
        }
        Ok(())
    }

    pub(crate) fn record_timing(&self, timing: V3RuntimeTimingSummary) -> Result<(), String> {
        let mut snapshot = self
            .inner
            .lock()
            .map_err(|_| "V3 runtime stream observation state lock is poisoned".to_string())?;
        if snapshot.timing.is_some() {
            return Err("V3 Runtime stream timing is already terminal".to_string());
        }
        snapshot.timing = Some(timing);
        Ok(())
    }
}

fn semantic_terminal_from_response_status(
    response_status: Option<&str>,
) -> Option<V3RuntimeSemanticTerminal> {
    match response_status.map(str::trim) {
        Some("completed" | "requires_action" | "done") => Some(V3RuntimeSemanticTerminal::Success),
        Some("failed" | "incomplete" | "cancelled" | "canceled" | "error") => {
            Some(V3RuntimeSemanticTerminal::Failure)
        }
        _ => None,
    }
}

#[derive(Clone)]
pub(crate) struct V3LiveSnapResponsesTransport<T> {
    pub(crate) inner: T,
    pub(crate) snapshots: V3LiveSnapProviderSnapshotRecorder,
}

impl V3LiveSnapResponsesTransport<ReqwestResponsesTransport> {
    pub(crate) fn with_default_transport() -> Self {
        Self {
            inner: crate::default_responses_transport().clone(),
            snapshots: V3LiveSnapProviderSnapshotRecorder::default(),
        }
    }
}

impl<T> V3LiveSnapResponsesTransport<T> {
    pub(crate) fn snapshots(&self) -> V3LiveSnapProviderSnapshotRecorder {
        self.snapshots.clone()
    }
}

#[async_trait::async_trait]
impl<T> ResponsesTransport for V3LiveSnapResponsesTransport<T>
where
    T: ResponsesTransport,
{
    async fn send(
        &self,
        request: V3Transport13ResponsesHttpRequest,
    ) -> Result<V3ProviderResp14Raw, V3ProviderError> {
        let attempt = self.snapshots.record_provider_request(&request)?;
        let result = self.inner.send(request).await;
        match result {
            Ok(raw) => self.snapshots.record_provider_response(attempt, raw),
            Err(error) => {
                self.snapshots.record_provider_error(attempt, &error)?;
                Err(error)
            }
        }
    }
}

#[derive(Clone, Default)]
pub(crate) struct V3LiveSnapProviderSnapshotRecorder {
    pub(crate) inner: Arc<Mutex<V3LiveSnapProviderSnapshotState>>,
}

#[derive(Default)]
pub(crate) struct V3LiveSnapProviderSnapshotState {
    pub(crate) requests: Vec<Value>,
    pub(crate) responses: Vec<Value>,
}

impl V3LiveSnapProviderSnapshotRecorder {
    pub(crate) fn record_provider_request(
        &self,
        request: &V3Transport13ResponsesHttpRequest,
    ) -> Result<usize, V3ProviderError> {
        let mut state = self.inner.lock().map_err(|_| V3ProviderError::Transport {
            request_id: request.request_id().to_string(),
            provider_id: request.provider_id().to_string(),
            reason: "V3 live snap provider request recorder lock is poisoned".to_string(),
        })?;
        let attempt = state.requests.len() + 1;
        state.requests.push(json!({
            "attempt": attempt,
            "request": request.provider_request_projection(),
        }));
        Ok(attempt)
    }

    pub(crate) fn record_provider_response(
        &self,
        attempt: usize,
        raw: V3ProviderResp14Raw,
    ) -> Result<V3ProviderResp14Raw, V3ProviderError> {
        let request_id = raw.request_id().to_string();
        let provider_id = raw.provider_id().to_string();
        let status = raw.status();
        let headers = raw.headers().to_vec();
        match raw.into_body() {
            V3ProviderResponseBody::Json(bytes) => {
                self.record_json_provider_response(
                    attempt,
                    &request_id,
                    &provider_id,
                    status,
                    &headers,
                    &bytes,
                )?;
                Ok(V3ProviderResp14Raw::from_json(
                    request_id,
                    provider_id,
                    status,
                    headers,
                    bytes,
                ))
            }
            V3ProviderResponseBody::Sse(stream) => {
                self.record_sse_provider_response_start(
                    attempt,
                    &request_id,
                    &provider_id,
                    status,
                    &headers,
                )?;
                let recorder = self.clone();
                let stream_request_id = request_id.clone();
                let stream_provider_id = provider_id.clone();
                let captured_stream = stream.map(move |chunk| match chunk {
                    Ok(bytes) => recorder
                        .append_sse_provider_response_chunk(
                            attempt,
                            &stream_request_id,
                            &stream_provider_id,
                            &bytes,
                        )
                        .map(|_| bytes),
                    Err(error) => recorder
                        .record_sse_provider_response_error(
                            attempt,
                            &stream_request_id,
                            &stream_provider_id,
                            &error,
                        )
                        .and(Err(error)),
                });
                Ok(V3ProviderResp14Raw::from_sse(
                    request_id,
                    provider_id,
                    status,
                    headers,
                    Box::pin(captured_stream),
                ))
            }
        }
    }

    pub(crate) fn record_provider_error(
        &self,
        attempt: usize,
        error: &V3ProviderError,
    ) -> Result<(), V3ProviderError> {
        match error {
            V3ProviderError::NotSent { .. } => Ok(()),
            V3ProviderError::HttpStatus { response } => self.record_json_provider_response(
                attempt,
                &response.request_id,
                &response.provider_id,
                response.status,
                &response.headers,
                &response.body,
            ),
            V3ProviderError::Transport {
                request_id,
                provider_id,
                ..
            }
            | V3ProviderError::ResponseBodyUnreadable {
                request_id,
                provider_id,
                ..
            }
            | V3ProviderError::InternalTransport {
                request_id,
                provider_id,
                ..
            }
            | V3ProviderError::WebSocketTransport {
                request_id,
                provider_id,
                ..
            }
            | V3ProviderError::SseBodyRead {
                request_id,
                provider_id,
                ..
            }
            | V3ProviderError::WebSocketProtocol {
                request_id,
                provider_id,
                ..
            }
            | V3ProviderError::WebSocketProviderEvent {
                request_id,
                provider_id,
                ..
            }
            | V3ProviderError::UnexpectedContentType {
                request_id,
                provider_id,
                ..
            }
            | V3ProviderError::ResponseBody {
                request_id,
                provider_id,
                ..
            }
            | V3ProviderError::MalformedSse {
                request_id,
                provider_id,
                ..
            }
            | V3ProviderError::ClientDisconnect {
                request_id,
                provider_id,
            }
            | V3ProviderError::ConcurrencyBusy {
                request_id,
                provider_id,
            } => self.record_transport_provider_error(attempt, request_id, provider_id, error),
            V3ProviderError::ProviderModelBindingMismatch {
                request_id,
                provider_id,
                ..
            } => self.record_transport_provider_error(attempt, request_id, provider_id, error),
            V3ProviderError::InvalidWireBody { request_id }
            | V3ProviderError::InvalidStreamIntent { request_id }
            | V3ProviderError::InvalidDataImage { request_id, .. }
            | V3ProviderError::NamespaceToolFlattenFailed { request_id, .. }
            | V3ProviderError::FunctionToolShapeFailed { request_id, .. } => {
                self.record_transport_provider_error(attempt, request_id, "unknown", error)
            }
            V3ProviderError::InvalidBaseUrl {
                request_id,
                provider_id,
                ..
            }
            | V3ProviderError::MissingAuthSecret {
                request_id,
                provider_id,
                ..
            }
            | V3ProviderError::AuthSecretRead {
                request_id,
                provider_id,
                ..
            }
            | V3ProviderError::OAuthCredential {
                request_id,
                provider_id,
                ..
            } => self.record_transport_provider_error(attempt, request_id, provider_id, error),
        }
    }

    pub(crate) fn record_json_provider_response(
        &self,
        attempt: usize,
        request_id: &str,
        provider_id: &str,
        status: u16,
        headers: &[V3ProviderResponseHeader],
        body: &[u8],
    ) -> Result<(), V3ProviderError> {
        let mut state = self.inner.lock().map_err(|_| V3ProviderError::Transport {
            request_id: request_id.to_string(),
            provider_id: provider_id.to_string(),
            reason: "V3 live snap provider response recorder lock is poisoned".to_string(),
        })?;
        state.responses.push(json!({
            "attempt": attempt,
            "response": {
                "requestId": request_id,
                "providerId": provider_id,
                "status": status,
                "headers": project_v3_provider_response_headers(headers),
                "bodyKind": "json",
                "body": project_v3_provider_response_body(body),
            }
        }));
        Ok(())
    }

    pub(crate) fn record_sse_provider_response_start(
        &self,
        attempt: usize,
        request_id: &str,
        provider_id: &str,
        status: u16,
        headers: &[V3ProviderResponseHeader],
    ) -> Result<(), V3ProviderError> {
        let mut state = self.inner.lock().map_err(|_| V3ProviderError::Transport {
            request_id: request_id.to_string(),
            provider_id: provider_id.to_string(),
            reason: "V3 live snap provider response recorder lock is poisoned".to_string(),
        })?;
        state.responses.push(json!({
            "attempt": attempt,
            "response": {
                "requestId": request_id,
                "providerId": provider_id,
                "status": status,
                "headers": project_v3_provider_response_headers(headers),
                "bodyKind": "sse",
                "rawSse": "",
            }
        }));
        Ok(())
    }

    pub(crate) fn append_sse_provider_response_chunk(
        &self,
        attempt: usize,
        request_id: &str,
        provider_id: &str,
        chunk: &[u8],
    ) -> Result<(), V3ProviderError> {
        let mut state = self.inner.lock().map_err(|_| V3ProviderError::Transport {
            request_id: request_id.to_string(),
            provider_id: provider_id.to_string(),
            reason: "V3 live snap provider response recorder lock is poisoned".to_string(),
        })?;
        let Some(Value::String(raw_sse)) = state
            .responses
            .iter_mut()
            .rev()
            .find(|entry| entry.get("attempt").and_then(Value::as_u64) == Some(attempt as u64))
            .and_then(|entry| entry.pointer_mut("/response/rawSse"))
        else {
            return Err(V3ProviderError::Transport {
                request_id: request_id.to_string(),
                provider_id: provider_id.to_string(),
                reason: format!(
                    "V3 live snap provider SSE response attempt {attempt} was not initialized"
                ),
            });
        };
        raw_sse.push_str(&String::from_utf8_lossy(chunk));
        Ok(())
    }

    pub(crate) fn record_sse_provider_response_error(
        &self,
        attempt: usize,
        request_id: &str,
        provider_id: &str,
        error: &V3ProviderError,
    ) -> Result<(), V3ProviderError> {
        let mut state = self.inner.lock().map_err(|_| V3ProviderError::Transport {
            request_id: request_id.to_string(),
            provider_id: provider_id.to_string(),
            reason: "V3 live snap provider response recorder lock is poisoned".to_string(),
        })?;
        let Some(entry) = state
            .responses
            .iter_mut()
            .rev()
            .find(|entry| entry.get("attempt").and_then(Value::as_u64) == Some(attempt as u64))
        else {
            return Err(V3ProviderError::Transport {
                request_id: request_id.to_string(),
                provider_id: provider_id.to_string(),
                reason: format!(
                    "V3 live snap provider SSE response attempt {attempt} was not initialized"
                ),
            });
        };
        if let Some(response) = entry.get_mut("response").and_then(Value::as_object_mut) {
            response.insert("streamError".to_string(), Value::String(error.to_string()));
        }
        Ok(())
    }

    pub(crate) fn record_transport_provider_error(
        &self,
        attempt: usize,
        request_id: &str,
        provider_id: &str,
        error: &V3ProviderError,
    ) -> Result<(), V3ProviderError> {
        let mut state = self.inner.lock().map_err(|_| V3ProviderError::Transport {
            request_id: request_id.to_string(),
            provider_id: provider_id.to_string(),
            reason: "V3 live snap provider response recorder lock is poisoned".to_string(),
        })?;
        state.responses.push(json!({
            "attempt": attempt,
            "response": {
                "requestId": request_id,
                "providerId": provider_id,
                "bodyKind": "transport_error",
                "error": error.to_string(),
            }
        }));
        Ok(())
    }

    pub(crate) fn provider_request_payload(&self) -> Option<Value> {
        let state = self.inner.lock().ok()?;
        if state.requests.is_empty() {
            return None;
        }
        Some(json!({
            "object": "routecodex.v3.provider_request_snapshots",
            "stage": "provider-request",
            "source": "runtime_provider_transport_cutpoint",
            "attempts": state.requests.clone(),
        }))
    }

    pub(crate) fn provider_response_payload(&self) -> Option<Value> {
        let state = self.inner.lock().ok()?;
        if state.responses.is_empty() {
            return None;
        }
        Some(json!({
            "object": "routecodex.v3.provider_response_snapshots",
            "stage": "provider-response",
            "source": "runtime_provider_transport_cutpoint",
            "attempts": state.responses.clone(),
        }))
    }

    pub(crate) fn into_payload(
        self,
        capture_provider_request: bool,
        capture_provider_response: bool,
    ) -> V3ResponsesRelayProviderSnapshots {
        V3ResponsesRelayProviderSnapshots {
            provider_request: capture_provider_request
                .then(|| self.provider_request_payload())
                .flatten(),
            provider_response: capture_provider_response
                .then(|| self.provider_response_payload())
                .flatten(),
        }
    }

    #[cfg(test)]
    pub(crate) fn provider_response_payload_for_selector(&self, selector: &str) -> Option<Value> {
        if routecodex_v3_debug::should_capture_v3_snapshot_stage(
            Some(selector),
            "provider-response",
        ) {
            self.provider_response_payload()
        } else {
            None
        }
    }
}

fn project_v3_provider_response_headers(headers: &[V3ProviderResponseHeader]) -> Value {
    Value::Array(
        headers
            .iter()
            .map(|header| {
                json!({
                    "name": header.name,
                    "value": String::from_utf8_lossy(&header.value).to_string(),
                })
            })
            .collect(),
    )
}

fn project_v3_provider_response_body(body: &[u8]) -> Value {
    serde_json::from_slice(body).unwrap_or_else(|_| {
        json!({
            "rawText": String::from_utf8_lossy(body).to_string(),
        })
    })
}

impl std::fmt::Debug for V3ResponsesRelayRuntimeOutput {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("V3ResponsesRelayRuntimeOutput")
            .field("status", &self.status)
            .field(
                "client_body",
                &match self.client_body {
                    V3ResponsesRelayClientBody::Json(_) => "json",
                    V3ResponsesRelayClientBody::Sse(_) => "sse",
                },
            )
            .field("node_trace", &self.node_trace)
            .field("error_chain", &self.error_chain)
            .field("observability", &self.observability)
            .field("stream_observation", &self.stream_observation)
            .field(
                "finalized_response",
                &self.finalized_response.as_ref().map(|_| "present"),
            )
            .field("protocol_direct_handoff", &self.protocol_direct_handoff)
            .finish()
    }
}

#[derive(Debug, thiserror::Error)]
pub enum V3ResponsesRelayRuntimeError {
    #[error(transparent)]
    Request(#[from] V3HubRelayRequestError),
    #[error(transparent)]
    Response(#[from] V3HubRelayResponseError),
    #[error("V3 Responses Relay client inbound canonicalization failed: {0}")]
    ClientInboundCanonical(String),
    #[error("V3 Hub static hook registry failed: {0}")]
    StaticRegistry(String),
    #[error("V3 Responses Relay target resolution failed: {0}")]
    Target(String),
    #[error("V3 Responses Relay provider pool exhausted after {attempted_candidates:?}")]
    ProviderPoolExhausted { attempted_candidates: Vec<String> },
    #[error("V3 Responses Relay provider contract failed: {0}")]
    Provider(#[from] V3ProviderError),
    #[error("V3 Responses Relay provider compat failed: {0}")]
    ProviderCompat(#[from] V3ProviderCompatError),
    #[error("V3 Responses Relay provider wire encoding failed: {0}")]
    ProviderWireEncoding(String),
    #[error("V3 Responses Relay provider health failed: {0}")]
    ProviderHealth(String),
    #[error("V3 Responses Relay JSON provider body is malformed: {0}")]
    ProviderJson(#[from] serde_json::Error),
    #[error("V3 Responses Relay provider SSE transport failed: {0}")]
    ProviderSseTransport(String),
    #[error("V3 Responses Relay provider response event codec failed: {0}")]
    ProviderResponseEventCodec(String),
    #[error("V3 Responses Relay provider response projection failed: {0}")]
    ProviderResponseProjection(String),
    #[error("V3 Responses Relay provider response body is empty for provider {provider_id}")]
    ProviderResponseEmpty { provider_id: String },
    #[error("V3 Responses Relay Runtime timing failed: {0}")]
    RuntimeTiming(String),
    #[error("V3 Responses Relay request execution control failed: {0}")]
    ExecutionControl(String),
    #[error("V3 Responses Relay response execution control failed: {0}")]
    ExecutionControlResponse(String),
    #[error(
        "V3 Responses Relay provider semantic failure provider_response_empty status 502: {0}"
    )]
    EmptyProviderAttempt(String),
    #[error("V3 Responses Relay provider application event {code}: {message}")]
    ProviderApplicationEvent { code: String, message: String },
    #[error("V3 Responses Relay provider semantic failure {code} status {status}: {message}")]
    ProviderResponseSemanticFailure {
        status: u16,
        code: String,
        message: String,
    },
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::V3RuntimeTimingSummary;
    use std::time::Duration;

    #[test]
    fn repeated_final_snapshot_merge_replaces_timing_without_growth_or_regression() {
        let observation = V3RuntimeStreamObservation::default();
        let final_round = V3RuntimeTimingSummary {
            runtime_total: Duration::from_millis(120),
            external: Duration::from_millis(100),
            internal: Duration::from_millis(20),
        };
        let request_total = V3RuntimeTimingSummary {
            runtime_total: Duration::from_millis(320),
            external: Duration::from_millis(300),
            internal: Duration::from_millis(20),
        };
        observation.record_timing(final_round).unwrap();

        let final_snapshot = V3RuntimeStreamObservationSnapshot {
            timing: Some(request_total),
            ..Default::default()
        };
        observation.merge_snapshot(&final_snapshot).unwrap();
        observation.merge_snapshot(&final_snapshot).unwrap();

        assert_eq!(observation.snapshot().unwrap().timing, Some(request_total));
    }
}
