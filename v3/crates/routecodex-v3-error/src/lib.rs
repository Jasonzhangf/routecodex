pub mod backoff_chip;
mod error_table;
pub mod policy_table;

/// Request-local recovery selected before settling a candidate failure.
/// Executing the action belongs to Provider, never to this pure policy module.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum V3AttemptRecoveryAction {
    None,
    StripUnsupportedOptionalParameter { path: String },
    RefreshOAuth,
}

use bytes::Bytes;
#[cfg(test)]
use routecodex_v3_debug::V3Debug01NodeEventRegistered;
use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum V3InternalErrorLane {
    Request,
    Response,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3InternalErrorCode {
    V3Server03HttpRequestRaw,
    V3Req04StandardizedResponses,
    V3Req04StandardizedChat,
    V3Router05RequestClassified,
    V3Router06RoutePoolResolved,
    V3Router07OpaqueTargetHitOnce,
    V3Target08KindClassified,
    V3Target09CandidateSetExpanded,
    V3Target10ConcreteProviderSelected,
    V3ResponsesDirect11Policy,
    V3Provider12ResponsesWirePayload,
    V3Transport13ResponsesHttpRequest,
    V3ProviderResp14Raw,
    V3DirectResp14ProviderProjectionPrepared,
    V3DirectResp14UnharvestableToolMarkup,
    V3HubRelayResp03UnharvestableToolMarkup,
    V3HubRelayResp03Processing,
    V3RelayClientFrameProcessing,
    V3DirectResp15ClientPayloadReady,
    V3Server16HttpFrame,
    V3DebugArtifact,
    V3ConfigManifestRuntime,
    V3StaticHookRegistry,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct V3InternalErrorRegistryEntry {
    pub code: &'static str,
    pub lane: V3InternalErrorLane,
    pub node_id: &'static str,
    pub owner_feature_id: &'static str,
    pub module_block: &'static str,
    pub title: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct V3InternalErrorEnvelope {
    pub internal_code: &'static str,
    pub lane: V3InternalErrorLane,
    pub node_id: &'static str,
    pub owner_feature_id: &'static str,
    pub module_block: &'static str,
    pub stage: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client_frame_store_cause: Option<V3AttemptStoreError>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", content = "detail", rename_all = "snake_case")]
pub enum V3AttemptStoreError {
    ResidenceDeadlineExceeded(String),
    LocalResourceExhausted(String),
    InvalidAttemptState(String),
    /// The committed transport cannot deliver the remaining governed tail.
    PostCommitGovernedTail(String),
}

impl std::fmt::Display for V3AttemptStoreError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::ResidenceDeadlineExceeded(message)
            | Self::LocalResourceExhausted(message)
            | Self::InvalidAttemptState(message)
            | Self::PostCommitGovernedTail(message) => formatter.write_str(message),
        }
    }
}

impl V3InternalErrorCode {
    pub const fn registry_entry(self) -> V3InternalErrorRegistryEntry {
        // @table:decisions object=InternalErrorRegistry module=error
        #[rustfmt::skip]
        const ROWS: &[(usize, V3InternalErrorRegistryEntry)] = &[
            (V3InternalErrorCode::V3Server03HttpRequestRaw as usize, V3InternalErrorRegistryEntry {
                code: "500-100",
                lane: V3InternalErrorLane::Request,
                node_id: "V3Server03HttpRequestRaw",
                owner_feature_id: "v3.config_server_full_function",
                module_block: "500-10x",
                title: "server request adapter internal failure",
            }),
            (V3InternalErrorCode::V3Req04StandardizedResponses as usize, V3InternalErrorRegistryEntry {
                code: "500-110",
                lane: V3InternalErrorLane::Request,
                node_id: "V3Req04StandardizedResponses",
                owner_feature_id: "v3.responses_direct_mvp_architecture",
                module_block: "500-11x",
                title: "responses request standardization internal failure",
            }),
            (V3InternalErrorCode::V3Req04StandardizedChat as usize, V3InternalErrorRegistryEntry {
                code: "500-111",
                lane: V3InternalErrorLane::Request,
                node_id: "V3Req04StandardizedChat",
                owner_feature_id: "v3.responses_direct_mvp_architecture",
                module_block: "500-11x",
                title: "chat request standardization internal failure",
            }),
            (V3InternalErrorCode::V3Router05RequestClassified as usize, V3InternalErrorRegistryEntry {
                code: "500-120",
                lane: V3InternalErrorLane::Request,
                node_id: "V3Router05RequestClassified",
                owner_feature_id: "v3.responses_direct_mvp_architecture",
                module_block: "500-12x",
                title: "router request classification internal failure",
            }),
            (V3InternalErrorCode::V3Router06RoutePoolResolved as usize, V3InternalErrorRegistryEntry {
                code: "500-130",
                lane: V3InternalErrorLane::Request,
                node_id: "V3Router06RoutePoolResolved",
                owner_feature_id: "v3.responses_direct_mvp_architecture",
                module_block: "500-13x",
                title: "route pool resolution internal failure",
            }),
            (V3InternalErrorCode::V3Router07OpaqueTargetHitOnce as usize, V3InternalErrorRegistryEntry {
                code: "500-131",
                lane: V3InternalErrorLane::Request,
                node_id: "V3Router07OpaqueTargetHitOnce",
                owner_feature_id: "v3.responses_direct_mvp_architecture",
                module_block: "500-13x",
                title: "opaque target hit internal failure",
            }),
            (V3InternalErrorCode::V3Target08KindClassified as usize, V3InternalErrorRegistryEntry {
                code: "500-140",
                lane: V3InternalErrorLane::Request,
                node_id: "V3Target08KindClassified",
                owner_feature_id: "v3.responses_direct_mvp_architecture",
                module_block: "500-14x",
                title: "target kind classification internal failure",
            }),
            (V3InternalErrorCode::V3Target09CandidateSetExpanded as usize, V3InternalErrorRegistryEntry {
                code: "500-141",
                lane: V3InternalErrorLane::Request,
                node_id: "V3Target09CandidateSetExpanded",
                owner_feature_id: "v3.responses_direct_mvp_architecture",
                module_block: "500-14x",
                title: "target candidate expansion internal failure",
            }),
            (V3InternalErrorCode::V3Target10ConcreteProviderSelected as usize, V3InternalErrorRegistryEntry {
                code: "500-142",
                lane: V3InternalErrorLane::Request,
                node_id: "V3Target10ConcreteProviderSelected",
                owner_feature_id: "v3.responses_direct_mvp_architecture",
                module_block: "500-14x",
                title: "concrete provider selection internal failure",
            }),
            (V3InternalErrorCode::V3ResponsesDirect11Policy as usize, V3InternalErrorRegistryEntry {
                code: "500-149",
                lane: V3InternalErrorLane::Request,
                node_id: "V3ResponsesDirect11Policy",
                owner_feature_id: "v3.responses_direct_mvp_architecture",
                module_block: "500-14x",
                title: "direct policy internal failure",
            }),
            (V3InternalErrorCode::V3Provider12ResponsesWirePayload as usize, V3InternalErrorRegistryEntry {
                code: "500-150",
                lane: V3InternalErrorLane::Request,
                node_id: "V3Provider12ResponsesWirePayload",
                owner_feature_id: "v3.debug_error_foundation",
                module_block: "500-15x",
                title: "provider wire payload internal failure",
            }),
            (V3InternalErrorCode::V3Transport13ResponsesHttpRequest as usize, V3InternalErrorRegistryEntry {
                code: "500-160",
                lane: V3InternalErrorLane::Request,
                node_id: "V3Transport13ResponsesHttpRequest",
                owner_feature_id: "v3.debug_error_foundation",
                module_block: "500-16x",
                title: "provider transport request internal failure",
            }),
            (V3InternalErrorCode::V3ProviderResp14Raw as usize, V3InternalErrorRegistryEntry {
                code: "500-200",
                lane: V3InternalErrorLane::Response,
                node_id: "V3ProviderResp14Raw",
                owner_feature_id: "v3.debug_error_foundation",
                module_block: "500-20x",
                title: "provider raw response internal failure",
            }),
            (V3InternalErrorCode::V3DirectResp14ProviderProjectionPrepared as usize, V3InternalErrorRegistryEntry {
                code: "500-210",
                lane: V3InternalErrorLane::Response,
                node_id: "V3DirectResp14ProviderProjectionPrepared",
                owner_feature_id: "v3.responses_direct_mvp_architecture",
                module_block: "500-21x",
                title: "direct provider projection internal failure",
            }),
            (V3InternalErrorCode::V3DirectResp14UnharvestableToolMarkup as usize, V3InternalErrorRegistryEntry {
                code: "500-211",
                lane: V3InternalErrorLane::Response,
                node_id: "V3DirectResp14ProviderProjectionPrepared",
                owner_feature_id: "v3.debug_error_foundation",
                module_block: "500-21x",
                title: "direct unharvestable tool markup internal failure",
            }),
            (V3InternalErrorCode::V3HubRelayResp03UnharvestableToolMarkup as usize, V3InternalErrorRegistryEntry {
                code: "500-231",
                lane: V3InternalErrorLane::Response,
                node_id: "V3HubRespChatProcess03Governed",
                owner_feature_id: "v3.anthropic_control_text_resp03",
                module_block: "500-23x",
                title: "relay unharvestable tool markup internal failure",
            }),
            (V3InternalErrorCode::V3HubRelayResp03Processing as usize, V3InternalErrorRegistryEntry {
                code: "500-230",
                lane: V3InternalErrorLane::Response,
                node_id: "V3HubRespChatProcess03Governed",
                owner_feature_id: "v3.anthropic_control_text_resp03",
                module_block: "500-23x",
                title: "relay response governance processing failure",
            }),
            (V3InternalErrorCode::V3RelayClientFrameProcessing as usize, V3InternalErrorRegistryEntry {
                code: "500-232",
                lane: V3InternalErrorLane::Response,
                node_id: "V3ServerRespOutbound06ClientFrame",
                owner_feature_id: "v3.unified_operation_runner_design",
                module_block: "500-23x",
                title: "relay client frame processing failure",
            }),
            (V3InternalErrorCode::V3DirectResp15ClientPayloadReady as usize, V3InternalErrorRegistryEntry {
                code: "500-220",
                lane: V3InternalErrorLane::Response,
                node_id: "V3DirectResp15ClientPayloadReady",
                owner_feature_id: "v3.responses_direct_mvp_architecture",
                module_block: "500-22x",
                title: "direct client payload projection internal failure",
            }),
            (V3InternalErrorCode::V3Server16HttpFrame as usize, V3InternalErrorRegistryEntry {
                code: "500-240",
                lane: V3InternalErrorLane::Response,
                node_id: "V3Server16HttpFrame",
                owner_feature_id: "v3.config_server_full_function",
                module_block: "500-24x",
                title: "server HTTP frame internal failure",
            }),
            (V3InternalErrorCode::V3DebugArtifact as usize, V3InternalErrorRegistryEntry {
                code: "500-300",
                lane: V3InternalErrorLane::Other,
                node_id: "V3DebugArtifact",
                owner_feature_id: "v3.debug_error_foundation",
                module_block: "500-30x",
                title: "debug artifact internal failure",
            }),
            (V3InternalErrorCode::V3ConfigManifestRuntime as usize, V3InternalErrorRegistryEntry {
                code: "500-320",
                lane: V3InternalErrorLane::Other,
                node_id: "V3Config05ManifestPublished",
                owner_feature_id: "v3.config_server_full_function",
                module_block: "500-32x",
                title: "config manifest runtime internal failure",
            }),
            (V3InternalErrorCode::V3StaticHookRegistry as usize, V3InternalErrorRegistryEntry {
                code: "500-330",
                lane: V3InternalErrorLane::Other,
                node_id: "V3StaticHookRegistry",
                owner_feature_id: "v3.debug_error_foundation",
                module_block: "500-33x",
                title: "static hook registry internal failure",
            }),
        ];
        routecodex_v3_fsm::select_id(ROWS, self as usize)
            .expect("missing internal error registry entry")
    }
}

pub fn build_v3_internal_error_envelope(
    code: V3InternalErrorCode,
    stage: &'static str,
) -> V3InternalErrorEnvelope {
    let entry = code.registry_entry();
    V3InternalErrorEnvelope {
        internal_code: entry.code,
        lane: entry.lane,
        node_id: entry.node_id,
        owner_feature_id: entry.owner_feature_id,
        module_block: entry.module_block,
        stage,
        client_frame_store_cause: None,
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum V3ExternalErrorKind {
    Provider,
    #[serde(rename = "provider")]
    ProviderApplicationEvent,
    Upstream,
    Client,
    Transport,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct V3ExternalErrorLink {
    pub kind: V3ExternalErrorKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub upstream_request_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

impl V3ExternalErrorLink {
    pub fn provider_http_status(&self) -> Option<u16> {
        if self.kind == V3ExternalErrorKind::Provider {
            self.status
        } else {
            None
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum V3ErrorSourceKind {
    InvalidRequest,
    RequestConflict,
    UnsupportedMediaType,
    PayloadTooLarge,
    MethodNotAllowed,
    PathNotFound,
    PendingEndpoint,
    ProviderFailure,
    ProviderCompatPayloadBoundaryViolation,
    TargetPoolExhausted,
    RuntimeFailure,
    ClientDisconnect,
    SuccessControl,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct V3Error01SourceRaised {
    pub source_kind: V3ErrorSourceKind,
    pub source_stage: &'static str,
    pub code: String,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub internal_error: Option<Box<V3InternalErrorEnvelope>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub external_error: Option<Box<V3ExternalErrorLink>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct V3Error02Classified {
    pub source: V3Error01SourceRaised,
    #[serde(skip)]
    flow: error_table::Flow,
    pub class: &'static str,
    pub terminal_state: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider_global_semantic_signature: Option<String>,
}

impl V3Error02Classified {
    /// Authoritative internal/external diagnostic status declared in `error_table`.
    pub fn diagnostic_status(&self, fallback_status: Option<u16>) -> u16 {
        let external_or_fallback = self
            .source
            .external_error
            .as_ref()
            .and_then(|error| error.status)
            .filter(|status| *status >= 400)
            .or(fallback_status);
        error_table::source_status(&self.source.source_kind, external_or_fallback).unwrap_or_else(
            || error_table::source_rule(&self.source.source_kind).diagnostic_status(&self.source),
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "scope", rename_all = "snake_case")]
pub enum V3ErrorActionScope {
    None,
    ProviderInstance {
        provider_id: String,
    },
    /// Complete provider identity for an automatic provider failure. The
    /// action must isolate the failed auth key and model; it never authorizes
    /// provider-wide or auth-key-wide exclusion.
    ProviderKeyModel {
        provider_id: String,
        auth_alias: String,
        model_id: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct V3ErrorActionPlan {
    pub scope: V3ErrorActionScope,
    pub reason: String,
    pub duration_ms: Option<u64>,
    pub retry_eligible: bool,
    pub health_affecting: bool,
    pub exhaustion_effect: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct V3Error03TargetLocalAction {
    pub classified: V3Error02Classified,
    pub action: V3ErrorActionPlan,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct V3Error04TargetExhaustionDecision {
    pub local_action: V3Error03TargetLocalAction,
    #[serde(skip)]
    authorization: Box<policy_table::Authorization>,
    pub route_pool_remaining_after_exclusion: usize,
    pub default_pool_available: bool,
    pub target_exhausted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct V3ProviderFailureSessionScope {
    server_id: String,
    routing_group: String,
    session_id: String,
    /// True when the session id came from a client control header and can
    /// therefore carry cross-request sticky selection. The request-local
    /// fallback (a synthesized `request-local-*` id) must not feed sticky
    /// state, because it is a fresh key per request.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    client_session: bool,
    /// Optional explicit key for route cache affinity and active-key sticky
    /// selection (for example `prompt_cache_key` on `/v1/responses`).
    /// Keeps `session_id` focused on the client session scope for logging and
    /// session-bound control state.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    route_affinity_key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    transport_pipeline_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    transport_port: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    transport_runtime_generation: Option<u64>,
}

impl V3ProviderFailureSessionScope {
    pub fn new(
        server_id: impl Into<String>,
        routing_group: impl Into<String>,
        session_id: impl Into<String>,
    ) -> Result<Self, String> {
        fn required(value: String, field: &str) -> Result<String, String> {
            let value = value.trim();
            if value.is_empty() {
                return Err(format!(
                    "provider failure session scope {field} cannot be empty"
                ));
            }
            Ok(value.to_string())
        }

        Ok(Self {
            server_id: required(server_id.into(), "server_id")?,
            routing_group: required(routing_group.into(), "routing_group")?,
            session_id: required(session_id.into(), "session_id")?,
            client_session: true,
            route_affinity_key: None,
            transport_pipeline_id: None,
            transport_port: None,
            transport_runtime_generation: None,
        })
    }

    /// Marks this scope as a synthesized per-request fallback rather than a
    /// client session. Such a scope must not participate in sticky selection.
    pub fn as_request_local(mut self) -> Self {
        self.client_session = false;
        self
    }

    /// Sets an explicit route cache affinity key (for example
    /// `prompt_cache_key` on `/v1/responses`) without altering `session_id`.
    pub fn with_route_affinity_key(mut self, key: impl Into<String>) -> Result<Self, String> {
        let key = key.into();
        let trimmed = key.trim();
        if trimmed.is_empty() {
            return Err(
                "provider failure session scope route_affinity_key cannot be empty".to_string(),
            );
        }
        self.route_affinity_key = Some(trimmed.to_string());
        Ok(self)
    }

    pub fn with_transport_handoff_scope(
        mut self,
        pipeline_id: impl Into<String>,
        port: u16,
        runtime_generation: u64,
    ) -> Result<Self, String> {
        let pipeline_id = pipeline_id.into();
        if pipeline_id.trim().is_empty() || runtime_generation == 0 {
            return Err("provider failure transport handoff scope is incomplete".to_string());
        }
        self.transport_pipeline_id = Some(pipeline_id);
        self.transport_port = Some(port);
        self.transport_runtime_generation = Some(runtime_generation);
        Ok(self)
    }

    pub fn server_id(&self) -> &str {
        &self.server_id
    }

    pub fn routing_group(&self) -> &str {
        &self.routing_group
    }

    pub fn session_id(&self) -> &str {
        &self.session_id
    }

    /// True when the session id came from a client control header. Only such a
    /// scope can carry sticky provider selection across requests.
    pub fn is_client_session(&self) -> bool {
        self.client_session
    }

    /// Key used for route cache affinity and active-key sticky selection.
    /// Prefers an explicit route affinity key (for example `prompt_cache_key`
    /// on `/v1/responses`), falling back to the client `session_id` when
    /// `client_session` is true, and returning `None` for request-local scopes.
    pub fn route_affinity_session_id(&self) -> Option<&str> {
        self.route_affinity_key
            .as_deref()
            .or_else(|| self.client_session.then_some(self.session_id.as_str()))
    }

    pub fn transport_handoff_scope(&self) -> Option<(&str, u16, u64)> {
        Some((
            self.transport_pipeline_id.as_deref()?,
            self.transport_port?,
            self.transport_runtime_generation?,
        ))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum V3Error05ExecutionAction {
    Reselect,
    ProjectTerminal,
    ClientDisconnected,
    RejectNonProviderError,
}

impl V3Error05ExecutionAction {
    pub fn observability_label(&self) -> &'static str {
        policy_table::action_rule(self).label
    }

    pub fn is_terminal(&self) -> bool {
        policy_table::action_rule(self).terminal
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct V3Error05ExecutionDecision {
    pub exhaustion: V3Error04TargetExhaustionDecision,
    pub action: V3Error05ExecutionAction,
}

impl V3Error05ExecutionDecision {
    #[allow(clippy::result_large_err)]
    pub fn try_into_terminal(self) -> Result<V3Error05TerminalDecision, Self> {
        // Public fields are mutable. Verify the original grant without running
        // successor policy again against potentially altered availability.
        if self.exhaustion.authorization.proves_terminal(&self) {
            Ok(V3Error05TerminalDecision(self))
        } else {
            Err(self)
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V3Error05TerminalDecision(V3Error05ExecutionDecision);

impl V3Error05TerminalDecision {
    pub fn execution(&self) -> &V3Error05ExecutionDecision {
        &self.0
    }

    fn into_execution(self) -> V3Error05ExecutionDecision {
        self.0
    }
}

/// The provider's real external HTTP response, retained across provider
/// attempts by the request owner. It keeps the status, headers, and original
/// body bytes; the body is never reformatted or truncated, and a failed body
/// read is recorded as such instead of being reported as a missing response.
///
/// The client *projection* eligibility rule (bug `705d624` keeps HTTP 502 out
/// of any client response) is deliberately not part of this type. A response
/// that is not eligible for client projection is still a real upstream
/// response, and recording it as evidence must not be blocked by the rule that
/// decides whether a client may see it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V3ExternalHttpWitness {
    status: u16,
    headers: Vec<(String, Vec<u8>)>,
    body: Bytes,
    body_read_failure: Option<String>,
    client_projection: Option<Box<V3ApplicationEventProjection>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct V3ApplicationEventProjection {
    code: String,
    response: V3ExternalHttpWitness,
}

impl V3ExternalHttpWitness {
    pub fn new(status: u16, headers: Vec<(String, Vec<u8>)>, body: Vec<u8>) -> Self {
        Self::from_shared_bytes(status, headers, Bytes::from(body))
    }

    pub fn from_shared_bytes(status: u16, headers: Vec<(String, Vec<u8>)>, body: Bytes) -> Self {
        Self {
            status,
            headers,
            body,
            body_read_failure: None,
            client_projection: None,
        }
    }

    /// Wire representation selected by Err06; original evidence stays intact.
    pub fn client_projection(&self) -> &Self {
        self.client_projection
            .as_ref()
            .map_or(self, |event| &event.response)
    }

    /// Mark that the response head was received but its body could not be read
    /// to completion. The status and headers are still real; only the body is
    /// incomplete.
    pub fn with_body_read_failure(mut self, reason: impl Into<String>) -> Self {
        self.body_read_failure = Some(reason.into());
        self
    }

    pub fn status(&self) -> u16 {
        self.status
    }

    pub fn headers(&self) -> &[(String, Vec<u8>)] {
        &self.headers
    }

    pub fn body(&self) -> &[u8] {
        &self.body
    }

    pub fn body_read_failure(&self) -> Option<&str> {
        self.body_read_failure.as_deref()
    }

    pub fn is_session_turn_limit_rejection(&self) -> bool {
        self.status == 400
            && self.body_read_failure.is_none()
            && serde_json::from_slice::<serde_json::Value>(&self.body).is_ok_and(|body| {
                body.pointer("/error/code")
                    .or_else(|| body.get("code"))
                    .and_then(serde_json::Value::as_str)
                    == Some("session_turn_limit_exceeded")
            })
    }
}

/// The provider failure terminal carries either the real upstream HTTP response
/// as private evidence, a qualified final response that the client boundary may
/// project, or no HTTP response at all.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum V3ProviderTerminalDisposition {
    /// A real upstream HTTP response was received and is recorded losslessly as
    /// provider-private evidence. This variant never authorizes client
    /// projection.
    ExternalHttp(V3ExternalHttpWitness),
    /// The current exhausted attempt returned a complete real non-2xx HTTP
    /// response. The Server may project it using the client entry protocol.
    ProjectExternalHttp(V3ExternalHttpWitness),
    /// No upstream HTTP response exists at all: the provider was never reached,
    /// or the transport failed before any response head arrived.
    NoResponse,
}

impl V3ProviderTerminalDisposition {
    /// Only the explicit, complete application-event row of Error06 sets this.
    pub fn application_event_code(&self) -> Option<&str> {
        let Self::ProjectExternalHttp(witness) = self else {
            return None;
        };
        witness
            .client_projection
            .as_ref()
            .map(|event| event.code.as_str())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct V3Error06ClientProjected {
    pub status: u16,
    pub body: serde_json::Value,
    pub chain: [&'static str; 6],
    #[serde(skip)]
    pub pool_exhausted: bool,
    /// Error02 classification projected as typed side-channel metadata; it is
    /// never merged into the normal client response body.
    pub error_class: &'static str,
    /// Stable source reason projected as typed side-channel metadata; it is
    /// never merged into the normal client response body.
    pub error_detail: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub health_action: Option<V3ErrorActionPlan>,
    /// The complete Error01 source retained internally across the Error05 ->
    /// Error06 boundary. It is private diagnostic state, never serialized into
    /// the public client projection.
    #[serde(skip)]
    pub diagnostic_source: V3Error01SourceRaised,
}

impl V3Error06ClientProjected {
    pub fn apply_source_status(&mut self, status: Option<u16>) {
        self.status = error_table::source_status(&self.diagnostic_source.source_kind, status)
            .unwrap_or(self.status);
    }
}

#[cfg(test)]
use error_table::internal_client_status;

#[cfg(test)]
#[test]
fn issuee63d2f2_unharvestable_tool_is_502_while_processing_damage_stays_599() {
    for code in [
        V3InternalErrorCode::V3DirectResp14UnharvestableToolMarkup,
        V3InternalErrorCode::V3HubRelayResp03UnharvestableToolMarkup,
    ] {
        let source = build_v3_error_01_source_raised_internal(
            V3ErrorSourceKind::RuntimeFailure,
            code.registry_entry().node_id,
            "unharvestable",
            "recognized incomplete tool invocation",
            code,
        );
        assert_eq!(internal_client_status(&source), 502);
    }
    let damage = build_v3_error_01_source_raised_internal(
        V3ErrorSourceKind::RuntimeFailure,
        "V3DirectResp14ProviderProjectionPrepared",
        "projection_damage",
        "genuine projection failure",
        V3InternalErrorCode::V3DirectResp14ProviderProjectionPrepared,
    );
    assert_eq!(internal_client_status(&damage), 599);
    let frame_damage = build_v3_error_01_source_raised_internal(
        V3ErrorSourceKind::RuntimeFailure,
        "V3DirectResp15ClientPayloadReady",
        "direct_sse_frame_operator_failed",
        "direct response frame operator failed",
        V3InternalErrorCode::V3DirectResp15ClientPayloadReady,
    );
    assert_eq!(internal_client_status(&frame_damage), 599);
    assert!(is_v3_recoverable_response_processing_source(&frame_damage));
    let relay_damage = build_v3_error_01_source_raised_internal(
        V3ErrorSourceKind::RuntimeFailure,
        "V3HubRespChatProcess03Governed",
        "relay_response_processing_failure",
        "genuine Relay processing failure",
        V3InternalErrorCode::V3HubRelayResp03Processing,
    );
    assert_eq!(internal_client_status(&relay_damage), 599);
    assert!(is_v3_recoverable_response_processing_source(&relay_damage));
}

pub fn build_v3_error_01_source_raised(
    source_kind: V3ErrorSourceKind,
    source_stage: &'static str,
    code: impl Into<String>,
    message: impl Into<String>,
) -> V3Error01SourceRaised {
    V3Error01SourceRaised {
        source_kind,
        source_stage,
        code: code.into(),
        message: message.into(),
        internal_error: None,
        external_error: None,
    }
}

pub fn build_v3_error_01_source_raised_internal(
    source_kind: V3ErrorSourceKind,
    source_stage: &'static str,
    code: impl Into<String>,
    message: impl Into<String>,
    internal_code: V3InternalErrorCode,
) -> V3Error01SourceRaised {
    error_table::validate_attachments(&source_kind, true, false)
        .unwrap_or_else(|message| panic!("{message}"));
    V3Error01SourceRaised {
        source_kind,
        source_stage,
        code: code.into(),
        message: message.into(),
        internal_error: Some(Box::new(build_v3_internal_error_envelope(
            internal_code,
            source_stage,
        ))),
        external_error: None,
    }
}

pub fn build_v3_relay_client_frame_store_source(
    cause: V3AttemptStoreError,
) -> V3Error01SourceRaised {
    let mut envelope = build_v3_internal_error_envelope(
        V3InternalErrorCode::V3RelayClientFrameProcessing,
        "V3ServerRespOutbound06ClientFrame",
    );
    let message = format!("client SSE framing failed: {cause}");
    envelope.client_frame_store_cause = Some(cause);
    V3Error01SourceRaised {
        source_kind: V3ErrorSourceKind::RuntimeFailure,
        source_stage: envelope.stage,
        code: "relay_client_frame_failed".to_owned(),
        message,
        internal_error: Some(Box::new(envelope)),
        external_error: None,
    }
}

pub fn build_v3_error_01_source_raised_external(
    source_kind: V3ErrorSourceKind,
    source_stage: &'static str,
    code: impl Into<String>,
    message: impl Into<String>,
    external_error: V3ExternalErrorLink,
) -> V3Error01SourceRaised {
    error_table::validate_attachments(&source_kind, false, true)
        .unwrap_or_else(|message| panic!("{message}"));
    V3Error01SourceRaised {
        source_kind,
        source_stage,
        code: code.into(),
        message: message.into(),
        internal_error: None,
        external_error: Some(Box::new(external_error)),
    }
}

pub fn build_v3_error_02_classified_from_v3_error_01(
    source: V3Error01SourceRaised,
) -> V3Error02Classified {
    try_build_v3_error_02_classified_from_v3_error_01(source, None)
        .unwrap_or_else(|message| panic!("{message}"))
}

pub fn try_build_v3_error_02_classified_from_v3_error_01(
    source: V3Error01SourceRaised,
    provider_global_semantic_signature: Option<String>,
) -> Result<V3Error02Classified, &'static str> {
    let (class, flow) = error_table::classify(&source)?;
    Ok(V3Error02Classified {
        class,
        terminal_state: error_table::terminal_state(flow),
        flow,
        source,
        provider_global_semantic_signature,
    })
}

/// Returns whether provider request/response processing carries an exact
/// registered internal code that may recover by excluding the failed attempt
/// and reselecting a later eligible candidate. The diagnostic reason string is
/// never sufficient.
pub fn is_v3_recoverable_response_processing_source(source: &V3Error01SourceRaised) -> bool {
    error_table::recovery(source).is_some()
}

/// Classify historical transient diagnostics without admitting a retry.
pub fn is_v3_retryable_transient_stage_code(source_stage: &str, code: &str) -> bool {
    // @table:decisions object=TransientStage module=error
    const STAGES: &[(&str, Option<bool>, Option<&str>)] = &[
        ("V3ProviderResp14Raw", Some(false), None),
        ("V3ProviderRespInbound01Raw", Some(false), None),
        (
            "V3Transport13ResponsesHttpRequest",
            None,
            Some(V3_TRANSIENT_TRANSPORT_HANG_CODE),
        ),
        (
            "V3ProviderReqOutbound09TransportRequest",
            None,
            Some(V3_TRANSIENT_TRANSPORT_HANG_CODE),
        ),
    ];
    routecodex_v3_fsm::select(STAGES, |row| {
        row.0 == source_stage
            && row
                .1
                .is_none_or(|http| http == code.starts_with("provider_http_"))
            && row.2.is_none_or(|expected| expected == code)
    })
    .is_some()
}

pub const V3_TRANSIENT_TRANSPORT_HANG_CODE: &str = "provider_response_header_timeout";

/// Canonical prefix for a provider response-header timeout. Direct and relay
/// policies classify any transport error carrying this reason prefix as the
/// health-neutral transient transport hang instead of an ordinary provider
/// transport failure.
pub const V3_PROVIDER_RESPONSE_HEADER_TIMEOUT_REASON_PREFIX: &str =
    "provider did not return response headers within configured SSE first-frame timeout";

/// Canonical reasons for a provider SSE stream that reached EOF before any
/// semantic business frame. The upstream already committed a response head
/// (the SSE stream existed), so this is an empty provider response, not a
/// request-side transport failure. Matching stays exact on purpose: a truncated
/// stream that already delivered business content and only missed its semantic
/// terminal keeps its transport classification.
pub const V3_PROVIDER_EMPTY_BEFORE_FIRST_FRAME_REASONS: &[&str] = &[
    "provider SSE stream ended before semantic first frame",
    "provider SSE stream ended before first frame",
];

/// Returns whether a provider transport reason denotes an SSE stream that ended
/// before its first semantic frame, i.e. an empty provider response rather than
/// a request-side transport failure.
pub fn is_v3_provider_empty_before_first_frame_reason(reason: &str) -> bool {
    V3_PROVIDER_EMPTY_BEFORE_FIRST_FRAME_REASONS.contains(&reason)
}

/// Returns whether a provider transport reason denotes the canonical
/// response-header wait timeout shared by direct and relay failure policies.
pub fn is_v3_provider_response_header_timeout_reason(reason: &str) -> bool {
    reason.starts_with(V3_PROVIDER_RESPONSE_HEADER_TIMEOUT_REASON_PREFIX)
}

pub fn build_v3_error_03_target_local_action_from_v3_error_02(
    classified: V3Error02Classified,
    scope: V3ErrorActionScope,
    candidates_remaining: usize,
) -> V3Error03TargetLocalAction {
    let (retry_eligible, effect, health_affecting) = policy_table::local(
        classified.flow,
        candidates_remaining > 0,
        error_table::source_rule(&classified.source.source_kind).health_if_scoped,
        scope != V3ErrorActionScope::None,
    );
    V3Error03TargetLocalAction {
        action: V3ErrorActionPlan {
            scope,
            reason: classified.source.code.clone(),
            // Error03 is deliberately parameter-free at this crate boundary;
            // cooldown duration is supplied by the compiled disposition path
            // at the runtime health owner.
            duration_ms: None,
            retry_eligible,
            health_affecting,
            exhaustion_effect: effect.to_string(),
        },
        classified,
    }
}

pub fn build_v3_error_04_target_exhaustion_decision_with_provider_availability(
    local_action: V3Error03TargetLocalAction,
    route_pool_remaining_after_exclusion: usize,
    default_pool_available: bool,
) -> V3Error04TargetExhaustionDecision {
    let authorization = policy_table::Authorization::issue(
        &local_action.classified,
        route_pool_remaining_after_exclusion,
        default_pool_available,
    );
    V3Error04TargetExhaustionDecision {
        local_action,
        target_exhausted: authorization.plan.exhausted,
        authorization: Box::new(authorization),
        route_pool_remaining_after_exclusion,
        default_pool_available,
    }
}

pub fn build_v3_error_05_execution_decision_from_v3_error_04(
    exhaustion: V3Error04TargetExhaustionDecision,
) -> V3Error05ExecutionDecision {
    let action = exhaustion.authorization.plan.action.clone();
    V3Error05ExecutionDecision { exhaustion, action }
}

pub fn is_v3_provider_pool_exhausted(exhaustion: &V3Error04TargetExhaustionDecision) -> bool {
    exhaustion.target_exhausted
        && error_table::source_rule(&exhaustion.local_action.classified.source.source_kind)
            .is_pool_source
}

pub fn build_v3_error_06_client_projected_from_v3_error_05(
    terminal: V3Error05TerminalDecision,
) -> V3Error06ClientProjected {
    let execution = terminal.into_execution();
    let error_class = execution.exhaustion.local_action.classified.class;
    let source = &execution.exhaustion.local_action.classified.source;
    let provider_pool_exhausted = is_v3_provider_pool_exhausted(&execution.exhaustion);
    let projection = policy_table::terminal::diagnostic(source, provider_pool_exhausted);
    let error_detail = projection.detail.to_owned();
    let status = projection.status;
    let health_action = execution
        .exhaustion
        .local_action
        .action
        .health_affecting
        .then(|| execution.exhaustion.local_action.action.clone());
    let public_code = projection.code;
    let public_message = projection.message;
    let error = serde_json::json!({
        "code": public_code,
        "message": public_message,
    });
    let body = routecodex_v3_debug::project_debug_value_verbatim(
        &routecodex_v3_debug::V3RedactionPolicy,
        serde_json::json!({ "error": error }),
    );
    V3Error06ClientProjected {
        status,
        body,
        chain: V3_ERROR_CHAIN_NODE_IDS,
        pool_exhausted: provider_pool_exhausted,
        error_class,
        error_detail,
        health_action,
        diagnostic_source: source.clone(),
    }
}

pub const V3_ERROR_CHAIN_NODE_IDS: [&str; 6] = [
    "V3Error01SourceRaised",
    "V3Error02Classified",
    "V3Error03TargetLocalAction",
    "V3Error04TargetExhaustionDecision",
    "V3Error05ExecutionDecision",
    "V3Error06ClientProjected",
];

#[derive(Debug, Clone)]
pub struct V3ErrorHandlingCenterInput {
    pub source: V3Error01SourceRaised,
    pub action_scope: V3ErrorActionScope,
    pub candidates_remaining: usize,
    pub source_status: Option<u16>,
}

pub struct V3ErrorHandlingCenter;

impl V3ErrorHandlingCenter {
    /// Classify the current provider terminal while keeping raw evidence
    /// separate from the client-projection qualification.
    pub fn provider_terminal_disposition_for_source(
        source: &V3Error01SourceRaised,
        target_exhausted: bool,
        witness: Option<V3ExternalHttpWitness>,
    ) -> V3ProviderTerminalDisposition {
        policy_table::terminal::disposition(source, target_exhausted, witness)
    }

    pub fn provider_terminal_disposition(
        terminal: V3Error05TerminalDecision,
        witness: Option<V3ExternalHttpWitness>,
    ) -> V3ProviderTerminalDisposition {
        let target_exhausted = is_v3_provider_pool_exhausted(&terminal.execution().exhaustion);
        Self::provider_terminal_disposition_for_source(
            &terminal
                .execution()
                .exhaustion
                .local_action
                .classified
                .source,
            target_exhausted,
            witness,
        )
    }

    pub fn project_terminal_decision(
        terminal: V3Error05TerminalDecision,
    ) -> V3Error06ClientProjected {
        build_v3_error_06_client_projected_from_v3_error_05(terminal)
    }

    pub fn project_terminal(decision: V3Error05ExecutionDecision) -> V3Error06ClientProjected {
        let terminal = decision.try_into_terminal().unwrap_or_else(|decision| {
            panic!(
                "nonterminal {:?} Error05 cannot enter V3Error06ClientProjected",
                decision.action
            )
        });
        Self::project_terminal_decision(terminal)
    }

    pub fn decide_provider(
        input: V3ErrorHandlingCenterInput,
        default_pool_available: bool,
    ) -> V3Error05ExecutionDecision {
        let classified = build_v3_error_02_classified_from_v3_error_01(input.source);
        let action = build_v3_error_03_target_local_action_from_v3_error_02(
            classified,
            input.action_scope,
            input.candidates_remaining,
        );
        let exhaustion = build_v3_error_04_target_exhaustion_decision_with_provider_availability(
            action,
            input.candidates_remaining,
            default_pool_available,
        );
        build_v3_error_05_execution_decision_from_v3_error_04(exhaustion)
    }

    pub fn handle(input: V3ErrorHandlingCenterInput) -> V3Error06ClientProjected {
        assert!(
            input.source.source_kind != V3ErrorSourceKind::ProviderFailure,
            "provider failure projection requires caller-owned route/default availability proof"
        );
        let source_status = input.source_status;
        let execution = Self::decide_provider(input, false);
        let mut projected = Self::project_terminal(execution);
        projected.apply_source_status(source_status);
        debug_assert!(
            projected.status >= 400,
            "V3 ErrorHandlingCenter must never project an error as HTTP success"
        );
        projected
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3HttpBoundaryErrorKind {
    MalformedJson,
    RequestInFlight,
    ContentTypeRequired,
    ContentTypeUnsupported,
    BodyTooLarge,
    MethodNotAllowed,
    PathNotFound,
    EndpointNotEnabled,
    WebSocketUpgradeRequired,
    WebSocketBetaRequired,
}

pub const fn v3_http_boundary_error_spec(
    kind: V3HttpBoundaryErrorKind,
) -> (V3ErrorSourceKind, &'static str, &'static str) {
    use V3ErrorSourceKind as Source;
    use V3HttpBoundaryErrorKind as Boundary;
    // @table:decisions object=HttpBoundary module=error
    #[rustfmt::skip]
    const HTTP: &[(usize, (Source, &str))] = &[
        (Boundary::MalformedJson as usize, (Source::InvalidRequest, "malformed_json")),
        (Boundary::RequestInFlight as usize, (Source::RequestConflict, "request_in_flight")),
        (Boundary::ContentTypeRequired as usize, (Source::UnsupportedMediaType, "content_type_required")),
        (Boundary::ContentTypeUnsupported as usize, (Source::UnsupportedMediaType, "content_type_unsupported")),
        (Boundary::BodyTooLarge as usize, (Source::PayloadTooLarge, "body_too_large")),
        (Boundary::MethodNotAllowed as usize, (Source::MethodNotAllowed, "method_not_allowed")),
        (Boundary::PathNotFound as usize, (Source::PathNotFound, "path_not_found")),
        (Boundary::EndpointNotEnabled as usize, (Source::PendingEndpoint, "endpoint_not_enabled")),
        (Boundary::WebSocketUpgradeRequired as usize, (Source::InvalidRequest, "websocket_upgrade_required")),
        (Boundary::WebSocketBetaRequired as usize, (Source::InvalidRequest, "websocket_beta_required")),
    ];
    let (source, code) = routecodex_v3_fsm::select_id(HTTP, kind as usize)
        .expect("missing or ambiguous HTTP boundary rule");
    (source, "V3Server03HttpRequestRaw", code)
}

pub fn v3_server_websocket_error_spec(
    code: &'static str,
) -> (V3ErrorSourceKind, &'static str, u16) {
    // @table:decisions object=ServerWebSocketError module=error
    const WS: &[(Option<&str>, V3ErrorSourceKind, u16)] = &[
        (
            Some("invalid_client_event"),
            V3ErrorSourceKind::InvalidRequest,
            400,
        ),
        (None, V3ErrorSourceKind::RuntimeFailure, 500),
    ];
    let row = routecodex_v3_fsm::ordered(WS, |r| r.0.is_none_or(|value| value == code))
        .expect("missing WebSocket boundary rule");
    (row.1, "V3ServerRespOutbound06ClientFrame", row.2)
}

pub fn raise_v3_sse_provider_failure(
    code: impl Into<String>,
    message: impl Into<String>,
) -> V3Error01SourceRaised {
    build_v3_error_01_source_raised(
        V3ErrorSourceKind::ProviderFailure,
        "V3ProviderRespInbound01Raw",
        code,
        message,
    )
}

pub fn raise_v3_sse_runtime_failure(
    source_stage: &'static str,
    code: impl Into<String>,
    message: impl Into<String>,
) -> V3Error01SourceRaised {
    build_v3_error_01_source_raised(
        V3ErrorSourceKind::RuntimeFailure,
        source_stage,
        code,
        message,
    )
}

pub fn raise_v3_sse_client_disconnect() -> V3Error01SourceRaised {
    build_v3_error_01_source_raised(
        V3ErrorSourceKind::ClientDisconnect,
        "V3ServerRespOutbound06ClientFrame",
        "client_disconnect",
        "client disconnected before provider SSE stream completed",
    )
}

/// A provider becoming unavailable after the client SSE response has been
/// committed is recoverable by the caller: close the stream at EOF so the
/// caller can replay the same entry. Internal response failures remain
/// explicit 599 terminals at the server boundary.
pub fn is_v3_sse_recoverable_disconnect_source(source: &V3Error01SourceRaised) -> bool {
    matches!(
        crate::sse_disposition::v3_sse_post_commit_disposition(source),
        crate::sse_disposition::V3SsePostCommitDisposition::CloseEof
    )
}

#[cfg(test)]
pub fn project_v3_post_commit_sse_source(
    source: V3Error01SourceRaised,
    status: u16,
) -> V3Error06ClientProjected {
    let projected_status = status;
    if matches!(source.source_kind, V3ErrorSourceKind::ProviderFailure) {
        // 例外证明：post-commit 阶段 SSE 事件已向客户端提交（200 + 已流出的
        // 帧），物理上无法 reroute/reselect；此处硬编码 0/false/false 走完整
        // Error01-06 链用于 post-commit console 观测与标准协议 error closeout；
        // 不允许把原始 Rust/Hyper body error 直接暴露给客户端。
        let classified = build_v3_error_02_classified_from_v3_error_01(source);
        let action = build_v3_error_03_target_local_action_from_v3_error_02(
            classified,
            V3ErrorActionScope::None,
            0,
        );
        let exhaustion = build_v3_error_04_target_exhaustion_decision_with_provider_availability(
            action, 0, false,
        );
        let decision = build_v3_error_05_execution_decision_from_v3_error_04(exhaustion);
        let terminal = decision
            .try_into_terminal()
            .expect("post-commit provider SSE source must project terminal Error05");
        let mut projected = V3ErrorHandlingCenter::project_terminal_decision(terminal);
        projected.status = projected_status;
        projected
    } else {
        let mut projected = V3ErrorHandlingCenter::handle(V3ErrorHandlingCenterInput {
            source,
            action_scope: V3ErrorActionScope::None,
            candidates_remaining: 0,
            source_status: Some(status),
        });
        projected.status = projected_status;
        projected
    }
}

#[cfg(test)]
pub fn project_v3_pending_endpoint_error(
    event: V3Debug01NodeEventRegistered,
) -> V3Error06ClientProjected {
    let source = build_v3_error_01_source_raised(
        V3ErrorSourceKind::PendingEndpoint,
        "V3Server03HttpRequestRaw",
        "not_implemented",
        format!(
            "V3 endpoint node is registered but not implemented: {} {} on {}",
            event.method, event.path, event.server_id
        ),
    );
    let mut projected = V3ErrorHandlingCenter::handle(V3ErrorHandlingCenterInput {
        source,
        action_scope: V3ErrorActionScope::None,
        candidates_remaining: 0,
        source_status: None,
    });
    projected.body["error"]["server_id"] = serde_json::Value::String(event.server_id);
    projected.body["error"]["method"] = serde_json::Value::String(event.method);
    projected.body["error"]["path"] = serde_json::Value::String(event.path);
    projected.body["error"]["debug_node"] = serde_json::Value::String(event.node_id.to_string());
    projected
}

mod active_keys;
pub use active_keys::{
    classify_v3_active_key_failure, is_v3_account_rotation_failure,
    normalize_v3_active_key_failure_source, plan_v3_active_key_recovery, V3ActiveKeyFailureClass,
    V3ActiveKeyRecoveryAction,
};
mod sse_disposition;

mod subscription;
#[cfg(test)]
mod tests;

pub use sse_disposition::{v3_sse_post_commit_disposition, V3SsePostCommitDisposition};
pub use subscription::{
    build_v3_provider_failure_action_from_v3_error_02, build_v3_provider_global_error_fingerprint,
    build_v3_provider_global_error_fingerprint_from_classified,
    v3_irrecoverable_provider_http_body_code, V3ProviderErrorFingerprint, V3ProviderFailureAction,
    V3ProviderHealthScope, V3ProviderRecoveryKind,
};

/// Provider compat payload boundary violation: provider request or response
/// payload carried a top-level RouteCodex control-like field (`semantics`,
/// `processed`, `processingMetadata`). This is the typed source classification
/// registered at the unique V3 error owner; the compat edge is the unique
/// source, and the typed Error01-06 chain is the unique projection.
pub const V3_PROVIDER_COMPAT_PAYLOAD_BOUNDARY_VIOLATION_CODE: &str =
    "provider_compat_payload_boundary_violation";

pub fn raise_v3_provider_compat_payload_boundary_violation(
    source_stage: &'static str,
    field: &'static str,
    reason: impl Into<String>,
) -> V3Error01SourceRaised {
    let message = format!(
        "{} field={} detail={}",
        V3_PROVIDER_COMPAT_PAYLOAD_BOUNDARY_VIOLATION_CODE,
        field,
        reason.into()
    );
    build_v3_error_01_source_raised_internal(
        V3ErrorSourceKind::RuntimeFailure,
        source_stage,
        V3_PROVIDER_COMPAT_PAYLOAD_BOUNDARY_VIOLATION_CODE,
        message,
        V3InternalErrorCode::V3Provider12ResponsesWirePayload,
    )
}
